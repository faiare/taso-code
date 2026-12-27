//! GraphQL の設定に書かれた、リモートのスキーマの在りかを読む。
//!
//! - GraphQL Config: <https://the-guild.dev/graphql/config/docs>
//! - GraphQL Code Generator: <https://the-guild.dev/graphql/codegen/docs/config-reference/codegen-config>
//! - `JetBrains` の GraphQL プラグインの `extensions.endpoints`
//!
//! 読むファイルは gql-taso-lsp と同じ。実行しないと分からないもの（`codegen.ts` など）は読まない。

use std::path::Path;

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::template::{Lookup, expand};
use super::yaml;

const PACKAGE: &str = "package.json";

/// 1 つの設定から読む数の上限。
const MAX_ENDPOINTS: usize = 100;

/// 取り方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// イントロスペクションを、POST で尋ねる。
    Post,
    /// イントロスペクションを、GET で尋ねる。
    Get,
    /// スキーマのファイルを、そのまま取る。`json` なら、イントロスペクションの結果。
    File { json: bool },
}

/// リモートのスキーマ。どれも、環境変数を値にする前の、書かれたままのもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub method: Method,
    /// 同じプロジェクトが、ローカルのスキーマも指している。言語サーバーは、それが見つかれば
    /// そちらだけを使う。
    pub has_local: bool,
}

impl Endpoint {
    /// 取ったスキーマを置く、外部ファイルの名前。
    ///
    /// 書かれたままの URL から決めるので、環境変数の中身（トークンなど）は入らない。
    pub fn file_name(&self) -> String {
        let mut place = self.url.as_str();
        if let Some((_, rest)) = place.split_once("://") {
            place = rest;
        }
        place = place.split(['?', '#']).next().unwrap_or_default();
        let mut slug = String::new();
        for ch in place.chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_') {
                slug.push(ch);
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
            if slug.len() >= 60 {
                break;
            }
        }
        let slug = slug.trim_matches(['-', '.', '_']);
        let slug = if slug.is_empty() { "schema" } else { slug };
        // 記号だけが違う URL を、同じファイルにしない。
        let digest = Sha256::digest(self.url.as_bytes());
        let hash = digest[..4]
            .iter()
            .fold(0_u32, |hash, byte| hash << 8 | u32::from(*byte));
        let extension = match self.method {
            Method::File { json: false } => "graphql",
            Method::Post | Method::Get | Method::File { json: true } => "json",
        };
        format!("{slug}-{hash:08x}.{extension}")
    }

    /// URL とヘッダーに書かれた文字列。
    pub fn written(&self) -> impl Iterator<Item = &str> {
        let headers = self.headers.iter().map(|(_, value)| value.as_str());
        std::iter::once(self.url.as_str()).chain(headers)
    }
}

/// 設定でありうるファイルか。中を見るまで、本当に設定かは分からない。
pub fn is_config(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| {
        name == ".graphqlrc"
            || name == PACKAGE
            || [".graphqlrc.", "graphql.config.", "codegen."]
                .iter()
                .find_map(|start| name.strip_prefix(start))
                .is_some_and(|extension| ["json", "yml", "yaml"].contains(&extension))
    })
}

/// 設定 `path` の中身 `source` に書かれた、リモートのスキーマ。書かれた順で、同じ URL は 1 つだけ。
pub fn endpoints(path: &Path, source: &str, lookup: Lookup) -> Vec<Endpoint> {
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.unwrap_or_default();
    let config = if name == PACKAGE {
        // GraphQL を使わない `package.json` は、読まずに済ませる。
        if !source.contains("\"graphql\"") {
            return Vec::new();
        }
        let package = serde_json::from_str::<Value>(source).ok();
        package.and_then(|mut package| package.get_mut("graphql").map(Value::take))
    } else {
        // `.graphqlrc` には、JSON も YAML も書ける。
        let json = serde_json::from_str(source).ok();
        json.or_else(|| (!has_extension(name, "json")).then(|| yaml::read(source))?)
    };
    let Some(config) = config else {
        return Vec::new();
    };
    let mut found = Found {
        lookup,
        endpoints: Vec::new(),
    };
    if name.starts_with("codegen.") {
        found.read_codegen(&config);
    } else {
        found.read_graphql_config(&config);
    }
    found.endpoints
}

struct Found<'a> {
    lookup: Lookup<'a>,
    endpoints: Vec<Endpoint>,
}

/// 1 つのプロジェクトのスキーマ。
#[derive(Default)]
struct Schemas {
    remote: Vec<Endpoint>,
    has_local: bool,
}

impl Found<'_> {
    fn read_graphql_config(&mut self, config: &Value) {
        match config.get("projects").and_then(Value::as_object) {
            Some(projects) => {
                for project in projects.values() {
                    // `projects: {名前: スキーマ}` とも書ける。
                    self.read_project(project);
                }
            }
            None => self.read_project(config),
        }
    }

    fn read_project(&mut self, project: &Value) {
        let mut schemas = Schemas::default();
        let schema = if project.is_object() {
            project.get("schema")
        } else {
            Some(project)
        };
        if let Some(schema) = schema {
            self.read_schema(schema, &mut schemas);
        }
        let endpoints = project
            .get("extensions")
            .and_then(|extensions| extensions.get("endpoints"))
            .and_then(Value::as_object);
        for endpoint in endpoints
            .into_iter()
            .flat_map(|endpoints| endpoints.values())
        {
            let url = endpoint.as_str().or_else(|| endpoint.get("url")?.as_str());
            if let Some(url) = url
                && self.is_remote(url)
            {
                schemas.remote.push(remote(url, Some(endpoint)));
            }
        }
        self.add(schemas);
    }

    /// 出力ごとの `schema` は、共通のものに足される。
    fn read_codegen(&mut self, config: &Value) {
        let mut shared = Schemas::default();
        if let Some(schema) = config.get("schema") {
            self.read_schema(schema, &mut shared);
        }
        let shared_is_local = shared.has_local;
        self.add(shared);
        let outputs = config.get("generates").and_then(Value::as_object);
        for output in outputs.into_iter().flat_map(|outputs| outputs.values()) {
            if let Some(schema) = output.get("schema") {
                let mut own = Schemas {
                    has_local: shared_is_local,
                    ..Schemas::default()
                };
                self.read_schema(schema, &mut own);
                self.add(own);
            }
        }
    }

    /// 文字列か、`{URL: {headers: …}}` か、その並び。
    fn read_schema(&self, schema: &Value, schemas: &mut Schemas) {
        match schema {
            Value::String(text) => self.read_pointer(text, None, schemas),
            Value::Array(items) => {
                for item in items.iter().filter(|item| !item.is_array()) {
                    self.read_schema(item, schemas);
                }
            }
            Value::Object(entries) => {
                for (text, options) in entries {
                    self.read_pointer(text, Some(options), schemas);
                }
            }
            _ => {}
        }
    }

    fn read_pointer(&self, text: &str, options: Option<&Value>, schemas: &mut Schemas) {
        let text = text.trim();
        if self.is_remote(text) {
            // 自作の読み取りでは、URL が何を指すか分からない。
            if options.is_none_or(|options| options.get("loader").is_none()) {
                schemas.remote.push(remote(text, options));
            }
        } else if !text.starts_with('!') && !text.contains("://") && !text.contains('\n') {
            schemas.has_local = true;
        }
    }

    /// `http` か `https` の URL か。値の分からない環境変数で始まるものは、スキーマのファイルの
    /// 名前で終わらなければ、URL とみなす。
    fn is_remote(&self, text: &str) -> bool {
        match expand(text, self.lookup) {
            Ok(url) => is_http(&url),
            Err(_) if text.starts_with("${") => !["graphql", "graphqls", "gql", "json"]
                .iter()
                .any(|extension| has_extension(text, extension)),
            Err(_) => is_http(text),
        }
    }

    fn add(&mut self, schemas: Schemas) {
        for mut endpoint in schemas.remote {
            endpoint.has_local = schemas.has_local;
            let is_known = self.endpoints.iter().any(|known| known.url == endpoint.url);
            if !is_known && self.endpoints.len() < MAX_ENDPOINTS {
                self.endpoints.push(endpoint);
            }
        }
    }
}

fn is_http(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn has_extension(path: &str, extension: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, own)| own == extension)
}

fn remote(url: &str, options: Option<&Value>) -> Endpoint {
    let option = |name: &str| options.and_then(|options| options.get(name));
    let headers = option("headers").and_then(Value::as_object);
    let headers = headers.into_iter().flatten().filter_map(|(name, value)| {
        let value = match value {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            Value::Bool(value) => value.to_string(),
            _ => return None,
        };
        Some((name.clone(), value))
    });
    let place = url.split(['?', '#']).next().unwrap_or_default();
    // YAML の `true` は、文字列として読まれる。
    let as_sdl = option("handleAsSDL").is_some_and(|it| *it == true || it == "true");
    let is_get = option("method")
        .and_then(Value::as_str)
        .is_some_and(|method| method.eq_ignore_ascii_case("get"));
    let is_sdl = ["graphql", "graphqls", "gql"]
        .iter()
        // `https://example.com/graphql` は、拡張子ではない。
        .any(|extension| has_extension(place, extension));
    let method = if as_sdl || is_sdl {
        Method::File { json: false }
    } else if has_extension(place, "json") {
        Method::File { json: true }
    } else if is_get {
        Method::Get
    } else {
        Method::Post
    };
    Endpoint {
        url: url.to_owned(),
        headers: headers.collect(),
        method,
        has_local: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.com/graphql";

    /// `vars` だけが値を持つ環境で、ファイル `name` の中身を読む。
    fn read_with(name: &str, source: &str, vars: &[(&str, &str)]) -> Vec<Endpoint> {
        let lookup = |wanted: &str| {
            let found = vars.iter().find(|(name, _)| *name == wanted);
            found.map(|(_, value)| (*value).to_owned())
        };
        endpoints(&Path::new("/project").join(name), source, &lookup)
    }

    fn read(name: &str, source: &str) -> Vec<Endpoint> {
        read_with(name, source, &[])
    }

    fn urls(endpoints: &[Endpoint]) -> Vec<&str> {
        let mut urls: Vec<_> = endpoints.iter().map(|it| it.url.as_str()).collect();
        urls.sort_unstable();
        urls
    }

    fn post(url: &str) -> Endpoint {
        Endpoint {
            url: url.to_owned(),
            headers: Vec::new(),
            method: Method::Post,
            has_local: false,
        }
    }

    fn header(name: &str, value: &str) -> (String, String) {
        (name.to_owned(), value.to_owned())
    }

    #[test]
    fn graphql_config_and_codegen_files_in_json_or_yaml_are_configurations() {
        for name in [
            ".graphqlrc",
            ".graphqlrc.json",
            ".graphqlrc.yml",
            ".graphqlrc.yaml",
            "graphql.config.json",
            "graphql.config.yml",
            "graphql.config.yaml",
            "codegen.json",
            "codegen.yml",
            "codegen.yaml",
            "package.json",
        ] {
            assert!(is_config(&Path::new("/p").join(name)), "{name}");
        }
        for name in [
            "codegen.ts",
            "codegen.js",
            "graphql.config.ts",
            "graphql.config.js",
            ".graphqlrc.toml",
            ".graphqlrc.ts",
            "graphqlrc.yml",
            "composer.json",
            "config.yml",
            "schema.graphql",
        ] {
            assert!(!is_config(&Path::new("/p").join(name)), "{name}");
        }
    }

    #[test]
    fn a_schema_url_is_read_from_json_and_yaml() {
        let json = format!(r#"{{"schema": "{URL}"}}"#);
        let yaml = format!("# comment\nschema: {URL}\n");
        for (name, source) in [
            (".graphqlrc", &json),
            (".graphqlrc", &yaml),
            (".graphqlrc.json", &json),
            (".graphqlrc.yml", &yaml),
            (".graphqlrc.yaml", &yaml),
            ("graphql.config.json", &json),
            ("graphql.config.yml", &yaml),
            ("codegen.json", &json),
            ("codegen.yml", &yaml),
        ] {
            assert_eq!(read(name, source), [post(URL)], "{name}: {source}");
        }
    }

    #[test]
    fn only_the_graphql_key_of_package_json_is_read() {
        let source = format!(r#"{{"name": "a", "graphql": {{"schema": "{URL}"}}}}"#);
        assert_eq!(read("package.json", &source), [post(URL)]);

        for source in [
            format!(r#"{{"schema": "{URL}"}}"#),
            format!(r#"{{"keywords": ["graphql"], "schema": "{URL}"}}"#),
            r#"{"dependencies": {"graphql": "^16.0.0"}}"#.to_owned(),
        ] {
            assert_eq!(read("package.json", &source), [], "{source}");
        }
    }

    #[test]
    fn a_list_of_schemas_gives_each_remote_one_in_order() {
        let source = "schema:\n  - https://a.example/graphql\n  - ./local.graphql\n  \
                      - https://b.example/graphql\n";
        let found = read(".graphqlrc.yml", source);
        let written: Vec<_> = found.iter().map(|it| it.url.as_str()).collect();
        assert_eq!(
            written,
            ["https://a.example/graphql", "https://b.example/graphql"]
        );
    }

    #[test]
    fn the_options_of_a_url_give_the_headers_and_the_method() {
        let source = "schema:\n  - https://example.com/graphql:\n      headers:\n        \
                      Authorization: Bearer ${TOKEN}\n      method: GET\n";
        let found = read(".graphqlrc.yml", source);

        assert_eq!(
            found,
            [Endpoint {
                url: URL.to_owned(),
                // 環境変数は、書かれたまま。
                headers: vec![header("Authorization", "Bearer ${TOKEN}")],
                method: Method::Get,
                has_local: false,
            }]
        );
    }

    #[test]
    fn the_method_follows_the_extension_and_the_options() {
        let sdl = Method::File { json: false };
        let json = Method::File { json: true };
        for (url, options, method) in [
            (URL, "{}", Method::Post),
            (URL, r#"{"method": "POST"}"#, Method::Post),
            (URL, r#"{"method": "GET"}"#, Method::Get),
            (URL, r#"{"handleAsSDL": true}"#, sdl),
            ("https://example.com/s.graphql", "{}", sdl),
            ("https://example.com/s.graphqls", "{}", sdl),
            ("https://example.com/s.gql", "{}", sdl),
            ("https://example.com/s.gql", r#"{"method": "GET"}"#, sdl),
            ("https://example.com/s.json", "{}", json),
            ("https://example.com/s.json", r#"{"method": "GET"}"#, json),
        ] {
            let source = format!(r#"{{"schema": {{"{url}": {options}}}}}"#);
            let found = read(".graphqlrc.json", &source);
            let methods: Vec<_> = found.iter().map(|it| it.method).collect();
            assert_eq!(methods, [method], "{source}");
        }
    }

    #[test]
    fn handle_as_sdl_is_read_from_yaml() {
        let source = format!("schema:\n  {URL}:\n    handleAsSDL: true\n");
        let found = read(".graphqlrc.yml", &source);
        assert_eq!(found[0].method, Method::File { json: false });
    }

    #[test]
    fn a_url_with_a_custom_loader_is_ignored() {
        let source = "schema:\n  - https://a.example/graphql:\n      loader: ./load.js\n  \
                      - https://b.example/graphql\n";
        assert_eq!(
            read(".graphqlrc.yml", source),
            [post("https://b.example/graphql")]
        );
    }

    #[test]
    fn every_project_is_read_as_a_configuration_or_a_schema() {
        let source = "projects:\n  one:\n    schema: https://one.example/graphql\n  \
                      two: https://two.example/graphql\n  three:\n    documents: src/*.ts\n";
        assert_eq!(
            urls(&read(".graphqlrc.yml", source)),
            ["https://one.example/graphql", "https://two.example/graphql"]
        );
    }

    #[test]
    fn the_schemas_of_codegen_outputs_are_read() {
        let source = "schema: https://shared.example/graphql\ngenerates:\n  a.ts:\n    \
                      schema: https://a.example/graphql\n  b.ts:\n    schema:\n      \
                      - https://b.example/graphql:\n          headers:\n            \
                      X-Key: k\n  c.ts:\n    plugins: [typescript]\n";
        let found = read("codegen.yml", source);

        assert_eq!(
            urls(&found),
            [
                "https://a.example/graphql",
                "https://b.example/graphql",
                "https://shared.example/graphql",
            ]
        );
        let b = found.iter().find(|it| it.url.contains("//b."));
        assert_eq!(b.unwrap().headers, [header("X-Key", "k")]);
    }

    #[test]
    fn the_endpoints_extension_is_read_as_a_url_or_with_headers() {
        let source = r#"{"schema": "schema.graphql", "extensions": {"endpoints": {
            "dev": "https://dev.example/graphql",
            "prod": {"url": "https://prod.example/graphql", "headers": {"X-Key": "k"}}
        }}}"#;
        let found = read(".graphqlrc.json", source);

        assert_eq!(
            urls(&found),
            [
                "https://dev.example/graphql",
                "https://prod.example/graphql"
            ]
        );
        let prod = found.iter().find(|it| it.url.contains("prod")).unwrap();
        assert_eq!(prod.headers, [header("X-Key", "k")]);
        assert!(found.iter().all(|it| it.has_local), "{found:?}");
    }

    #[test]
    fn the_same_url_is_given_once() {
        let source = format!(
            r#"{{"projects": {{
                "a": {{"schema": "{URL}"}},
                "b": {{"schema": ["{URL}", "{URL}"], "extensions": {{"endpoints": {{"d": "{URL}"}}}}}}
            }}}}"#
        );
        assert_eq!(urls(&read(".graphqlrc.json", &source)), [URL]);
    }

    #[test]
    fn a_local_schema_of_the_same_project_is_noted() {
        for (local, has_local) in [
            ("./schema.graphql", true),
            ("src/**/*.graphql", true),
            // 除外は、スキーマを指さない。
            ("!./ignored.graphql", false),
            ("https://other.example/graphql", false),
        ] {
            let source = format!(r#"{{"schema": ["{URL}", "{local}"]}}"#);
            let found = read(".graphqlrc.json", &source);
            assert_eq!(found[0].has_local, has_local, "{local}");
        }
        let source = "projects:\n  a:\n    schema: https://a.example/graphql\n  \
                      b:\n    schema: ./b.graphql\n";
        assert!(!read(".graphqlrc.yml", source)[0].has_local);
    }

    #[test]
    fn a_url_starting_with_a_variable_is_judged_by_its_value_or_its_extension() {
        let remote = |url: &str, vars: &[(&str, &str)]| {
            let source = format!(r#"{{"schema": "{url}"}}"#);
            read_with(".graphqlrc.json", &source, vars)
        };
        let vars = [("API", "https://api.example"), ("DIR", "./schemas")];
        // 値があればそれで判断し、書かれたままを返す。
        assert_eq!(remote("${API}/graphql", &vars), [post("${API}/graphql")]);
        assert_eq!(remote("${DIR}/graphql", &vars), []);
        // 値がなければ、スキーマのファイルの名前で終わらないものを URL とみなす。
        for url in ["${UNSET}", "${UNSET}/graphql"] {
            assert_eq!(remote(url, &[]), [post(url)], "{url}");
        }
        for url in [
            "${UNSET}/a.graphql",
            "${UNSET}/a.graphqls",
            "${UNSET}/a.gql",
            "${UNSET}/a.json",
        ] {
            assert_eq!(remote(url, &[]), [], "{url}");
        }
        // 既定の値があれば、それで判断する。
        assert_eq!(remote("${UNSET:./local}", &[]), []);
        assert_eq!(remote("${UNSET:http://localhost:4000}", &[]).len(), 1);
    }

    #[test]
    fn a_configuration_without_a_remote_schema_gives_nothing() {
        for source in [
            "schema: ./schema.graphql\n",
            "schema: ftp://example.com/schema\n",
            "documents: https://example.com/graphql\n",
            "",
            "- a\n- b\n",
            "just text\n",
            "schema: 1\n",
        ] {
            assert_eq!(read(".graphqlrc.yml", source), [], "{source:?}");
        }
    }

    #[test]
    fn a_broken_configuration_gives_nothing() {
        for (name, source) in [
            (
                ".graphqlrc.json",
                r#"{"schema": "https://a.example/graphql""#,
            ),
            ("codegen.json", "schema: https://a.example/graphql"),
            (
                "package.json",
                r#"{"graphql": {"schema": "https://a.example/graphql"}"#,
            ),
            (".graphqlrc.yml", "schema: \"https://a.example/graphql\n"),
            (".graphqlrc.yml", "schema: [https://a.example/graphql\n"),
        ] {
            assert_eq!(read(name, source), [], "{name}: {source}");
        }
    }

    #[test]
    fn an_unclosed_json_object_is_not_read_as_yaml() {
        let source = r#"{"schema": "https://a.example/graphql""#;
        for name in [".graphqlrc", ".graphqlrc.yml"] {
            assert_eq!(read(name, source), [], "{name}");
        }
    }

    #[test]
    fn the_file_name_is_a_single_visible_name_with_the_extension_of_the_schema() {
        for url in [
            URL,
            "https://example.com/.hidden/../x",
            "https://.../",
            "http://[::1]:4000/graphql?a=/b#c",
            "${URL}",
            "${A}/${B}",
            "https://例え.jp/スキーマ",
        ] {
            let name = post(url).file_name();
            assert!(!name.starts_with('.'), "{url}: {name}");
            assert!(!name.contains('/'), "{url}: {name}");
            assert!(!name.chars().any(char::is_control), "{url}: {name}");
            let extension = Path::new(&name).extension();
            assert_eq!(extension, Some("json".as_ref()), "{url}: {name}");
            assert!(name.len() <= 255, "{url}: {name}");
        }
        let sdl = Endpoint {
            method: Method::File { json: false },
            ..post(URL)
        };
        let name = sdl.file_name();
        assert_eq!(Path::new(&name).extension(), Some("graphql".as_ref()));
        let long = format!("https://example.com/{}", "a".repeat(1000));
        assert!(post(&long).file_name().len() <= 255);
    }

    #[test]
    fn different_urls_have_different_file_names() {
        let long = "a".repeat(200);
        let urls = [
            URL.to_owned(),
            "http://example.com/graphql".to_owned(),
            "https://example.com/graphql/".to_owned(),
            "https://example.com/graphql?v=2".to_owned(),
            "https://example-com/graphql".to_owned(),
            format!("https://example.com/{long}1"),
            format!("https://example.com/{long}2"),
        ];
        let names: std::collections::HashSet<_> =
            urls.iter().map(|url| post(url).file_name()).collect();
        assert_eq!(names.len(), urls.len(), "{names:?}");
    }

    #[test]
    fn the_file_name_does_not_contain_the_values_of_variables() {
        let vars = [("TOKEN", "s3cretvalue"), ("HOST", "private.example")];
        let source = r#"{"schema": {"https://${HOST}/graphql?key=${TOKEN}": {
            "headers": {"Authorization": "${TOKEN}"}
        }}}"#;
        let found = read_with(".graphqlrc.json", source, &vars);

        let name = found[0].file_name();
        assert!(!name.contains("s3cretvalue"), "{name}");
        assert!(!name.contains("private"), "{name}");
    }
}
