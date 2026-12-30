//! 言語の定義が宣言した欄（[`Field`]）を、構成のダイアログに出す。

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{
    Input as InputBox, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::{
    AnyElement, AppContext as _, Context, ElementId, Entity, IntoElement as _, Subscription,
    Window, px,
};

use crate::debugger::adapters::{Field, Input, Language, Values};
use crate::localization;

/// ダイアログに出している 1 つの欄。
pub struct LanguageField {
    pub field: &'static Field,
    editor: Editor,
    _changes: Option<Subscription>,
}

enum Editor {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
    /// 値は構成の側だけが持つ。
    Choice,
}

/// 選んでいる値。選んでいなければ、先頭（既定）。
fn chosen(field: &Field, values: &Values) -> Option<&'static str> {
    let Input::Choice(choices) = field.input else {
        return None;
    };
    let value = values.get(field.key).map(String::as_str);
    let known = choices.iter().find(|(choice, _)| Some(*choice) == value);
    Some(known.or(choices.first())?.0)
}

/// ほかの欄で選んでいるものから決まる、`field` を出すかどうか。
pub fn is_shown(field: &Field, language: &dyn Language, values: &Values) -> bool {
    field.when.is_none_or(|(key, shown_for)| {
        let on = language.fields().iter().find(|on| on.key == key);
        on.is_some_and(|on| chosen(on, values).is_some_and(|value| shown_for.contains(&value)))
    })
}

impl LanguageField {
    /// `report` には、打つたびに欄の鍵と値を渡す。
    pub fn new<T: 'static>(
        field: &'static Field,
        value: String,
        report: fn(&mut T, &'static str, String, &mut Context<T>),
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let (editor, changes) = match field.input {
            Input::Line => {
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    localization::set_placeholder(&mut input, field.placeholder, window, cx);
                    input.set_value(value, window, cx);
                    input
                });
                let changes = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        report(this, field.key, value, cx);
                    }
                });
                (Editor::Line(input), Some(changes))
            }
            Input::Lines => {
                let input = cx.new(|cx| {
                    let mut input =
                        TextareaState::new(window, cx).placeholder((field.placeholder)());
                    input.set_value(value, window, cx);
                    input
                });
                let changes = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        report(this, field.key, value, cx);
                    }
                });
                (Editor::Lines(input), Some(changes))
            }
            Input::Choice(_) => (Editor::Choice, None),
        };
        Self {
            field,
            editor,
            _changes: changes,
        }
    }

    pub fn render<T: 'static>(
        &self,
        values: &Values,
        choose: fn(&mut T, &'static Field, &'static str, &mut Window, &mut Context<T>),
        cx: &Context<T>,
    ) -> AnyElement {
        let field = self.field;
        let label = (field.label)();
        match &self.editor {
            Editor::Line(input) => InputBox::new(input).aria_label(label).into_any_element(),
            Editor::Lines(input) => Textarea::new(input)
                .h(px(72.))
                .aria_label(label)
                .into_any_element(),
            Editor::Choice => {
                let Input::Choice(choices) = field.input else {
                    unreachable!("only choice fields have no editor");
                };
                let chosen = chosen(field, values);
                let name = choices.iter().find(|(choice, _)| Some(*choice) == chosen);
                let name = name.map_or("", |(_, name)| name());
                let this = cx.entity().downgrade();
                Button::new(ElementId::Name(field.key.into()))
                    .outline()
                    .accessibility_label(format!("{label}: {name}"))
                    .label(name)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        choices.iter().fold(menu, |menu, (value, name)| {
                            let this = this.clone();
                            menu.item(
                                PopupMenuItem::new(name())
                                    .checked(Some(*value) == chosen)
                                    .on_click(move |_, window, cx| {
                                        this.update(cx, |this, cx| {
                                            choose(this, field, value, window, cx);
                                        })
                                        .ok();
                                    }),
                            )
                        })
                    })
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_shown;
    use crate::debugger::adapters::{Values, language};

    #[test]
    fn fields_follow_the_chosen_way_to_start() {
        let node = language("node").unwrap();
        let shown = |values: &Values| -> Vec<&str> {
            let fields = node.fields().iter();
            fields
                .filter(|field| is_shown(field, node, values))
                .map(|field| field.key)
                .collect()
        };
        // 選んでいなければ、先頭のもの。知らない値も同じ。
        assert_eq!(shown(&Values::new()), ["mode", "program", "args"]);
        let mode = |mode: &str| Values::from([("mode".to_owned(), mode.to_owned())]);
        assert_eq!(shown(&mode("unknown")), ["mode", "program", "args"]);
        assert_eq!(shown(&mode("command")), ["mode", "command"]);
        assert_eq!(shown(&mode("attach")), ["mode", "port"]);
    }
}
