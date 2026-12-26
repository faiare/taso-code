(comment) @comment

(string) @string

(number) @number

(method) @function

(member) @property

; キーワードと同じ名前の関数。
((call) @function
  (#match? @function "^(?i:char|date|if|insert|left|month|replace|right|time|timestamp|year)$"))

([
  (name)
  (call)
] @type
  (#match? @type "^(?i:bigint|bigserial|binary|bit|blob|bool|boolean|bytea|char|character|clob|date|datetime|datetime2|decimal|double|enum|float|int|int2|int4|int8|integer|interval|json|jsonb|longblob|longtext|mediumint|mediumtext|money|nchar|number|numeric|nvarchar|precision|real|serial|smallint|smallserial|text|time|timestamp|timestamptz|tinyint|tinytext|uniqueidentifier|unsigned|uuid|varbinary|varchar|varchar2|varying|year)$"))

([
  (name)
  (call)
] @keyword
  (#match? @keyword "^(?i:add|after|all|alter|analyze|and|any|as|asc|authorization|auto_increment|autoincrement|before|begin|between|both|by|call|cascade|case|check|cluster|collate|column|comment|commit|concurrently|conflict|constraint|create|cross|current|cursor|database|declare|default|deferrable|deferred|definer|delete|delimiter|desc|describe|distinct|do|drop|each|else|elseif|elsif|end|engine|escape|except|exception|exec|execute|exists|explain|extension|fetch|filter|first|following|for|foreign|from|full|function|generated|go|grant|group|grouping|having|identity|if|ignore|ilike|immediate|immutable|in|index|inner|inout|insert|instead|intersect|into|is|isolation|join|key|language|last|lateral|leading|left|like|limit|local|lock|loop|materialized|merge|minus|natural|next|no|not|nothing|nulls|of|offset|on|only|or|order|out|outer|over|partition|perform|plpgsql|policy|pragma|preceding|prepare|primary|procedure|qualify|raise|range|recursive|references|refresh|release|rename|repeatable|replace|restrict|return|returning|returns|revoke|right|rollback|rollup|row|rows|savepoint|schema|security|select|sequence|serializable|set|show|similar|some|stable|start|table|tablespace|temp|temporary|then|to|top|trailing|transaction|trigger|truncate|unbounded|union|unique|update|use|using|vacuum|values|view|volatile|when|where|while|window|with|without)$"))

((name) @boolean
  (#match? @boolean "^(?i:true|false)$"))

((name) @constant
  (#match? @constant "^(?i:null)$"))

(call) @function

(name) @variable
