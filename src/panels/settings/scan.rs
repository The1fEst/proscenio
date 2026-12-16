use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Translated(String),
    Punct(char),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: Vec<String>,
    pub title: String,
}

struct Container {
    title: Option<String>,
    parent: Option<String>,
}

const SECTIONS: [&str; 2] = ["section", "busy_section"];
const SUBSECTIONS: [&str; 2] = ["subsection", "unkept_subsection"];
const ITERATOR_METHODS: [&str; 3] = ["iter", "into_iter", "copied"];
const MUTATING_METHODS: [&str; 4] = ["push", "extend", "insert", "append"];
const MAX_EXPANSION_PASSES: usize = 4;
const TITLED_CALLS: [(&str, usize); 3] = [
    ("font_label", 1),
    ("profile_choice", 2),
    ("option_combo", 3),
];

pub fn settings(source: &str) -> Vec<Found> {
    scan_source(source).0
}

pub fn find_unresolved_titles(source: &str) -> Vec<String> {
    scan_source(source).1
}

fn scan_source(source: &str) -> (Vec<Found>, Vec<String>) {
    let (expanded, mutated_tables) = expand_tables(tokenize(source));
    let tokens = strip_translation_calls(expanded);
    let mut unresolved = mutated_tables;
    let mut containers: HashMap<String, Container> = HashMap::new();
    let mut results: Vec<Found> = Vec::new();
    for index in 0..tokens.len() {
        if tokens[index] == Token::Ident("let".into()) {
            bind(&tokens, index, &mut containers);
            continue;
        }
        if let Some(fields) = struct_literal_at(&tokens, index) {
            let path = enclosing_container(&tokens, index, &containers)
                .map(|parent| path_of(&containers, &parent))
                .unwrap_or_default();
            for entry in struct_settings(&fields, path) {
                if !results.contains(&entry) {
                    results.push(entry);
                }
            }
            continue;
        }
        let Some((name, arguments)) = call_at(&tokens, index) else {
            continue;
        };
        let is_method_call = index > 0 && tokens[index - 1] == Token::Punct('.');
        let titled = TITLED_CALLS
            .iter()
            .find(|(call, _)| *call == name)
            .and_then(|(_, at)| arguments.get(*at));
        let title_arguments = if let Some(argument) = titled {
            vec![*argument]
        } else if is_method_call && (SECTIONS.contains(&name) || SUBSECTIONS.contains(&name)) {
            arguments.get(1).copied().into_iter().collect()
        } else if name.ends_with("notice") {
            Vec::new()
        } else {
            arguments
                .windows(2)
                .filter(|pair| is_icon(pair[0]))
                .map(|pair| pair[1])
                .collect::<Vec<_>>()
        };
        for argument in title_arguments {
            if let Some(ident) = find_unresolved_name(argument) {
                unresolved.push(ident);
            }
        }
        let entry = if let Some(argument) = titled {
            let parent = arguments
                .iter()
                .filter_map(|argument| container_name(argument))
                .find(|name| containers.contains_key(name))
                .or_else(|| enclosing_container(&tokens, index, &containers));
            let path = parent
                .map(|parent| path_of(&containers, &parent))
                .unwrap_or_default();
            let title_tokens = match argument {
                [Token::Punct('('), first, Token::Punct(','), ..] => std::slice::from_ref(first),
                other => other,
            };
            title(title_tokens).map(|title| Found { path, title })
        } else if is_method_call && SECTIONS.contains(&name) {
            arguments
                .get(1)
                .and_then(|title| literal(title))
                .map(|title| Found {
                    path: Vec::new(),
                    title,
                })
        } else if is_method_call && SUBSECTIONS.contains(&name) {
            let path = arguments
                .first()
                .and_then(|parent| container_name(parent))
                .map(|parent| path_of(&containers, &parent))
                .unwrap_or_default();
            arguments
                .get(1)
                .and_then(|title| literal(title))
                .map(|title| Found { path, title })
        } else if name == "notice" {
            None
        } else {
            control(&arguments, &containers).map(|mut entry| {
                if entry.path.is_empty()
                    && let Some(parent) = enclosing_container(&tokens, index, &containers)
                {
                    entry.path = path_of(&containers, &parent);
                }
                entry
            })
        };
        if let Some(entry) = entry.filter(|entry| !entry.title.is_empty())
            && !results.contains(&entry)
        {
            results.push(entry);
        }
    }
    (results, unresolved)
}

fn control(arguments: &[&[Token]], containers: &HashMap<String, Container>) -> Option<Found> {
    let tuple = arguments.iter().find_map(|argument| match argument {
        [
            Token::Punct('('),
            icon @ Token::Str(_),
            Token::Punct(','),
            label @ Token::Str(_),
            Token::Punct(')'),
        ] => parse_icon_title(std::slice::from_ref(icon), std::slice::from_ref(label)),
        _ => None,
    });
    let title = tuple.or_else(|| {
        arguments
            .windows(2)
            .find_map(|pair| parse_icon_title(pair[0], pair[1]))
    })?;
    let path = arguments
        .iter()
        .filter_map(|argument| container_name(argument))
        .find(|name| containers.contains_key(name))
        .map(|parent| path_of(containers, &parent))
        .unwrap_or_default();
    Some(Found { path, title })
}

fn parse_icon_title(icon: &[Token], label: &[Token]) -> Option<String> {
    is_icon(icon).then(|| title(label))?
}

fn is_icon(argument: &[Token]) -> bool {
    literal(argument).is_some_and(|icon| {
        icon.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    })
}

fn find_unresolved_name(argument: &[Token]) -> Option<String> {
    match argument {
        [Token::Translated(name)] | [Token::Punct('&'), Token::Translated(name)] => {
            Some(name.clone())
        }
        [Token::Punct('&'), Token::Ident(call), ..]
            if call == "trf" && title(argument).is_none() =>
        {
            Some("trf".to_owned())
        }
        _ => None,
    }
}

fn find_group_end(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_at_commas(tokens: &[Token]) -> Vec<&[Token]> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => depth -= 1,
            Token::Punct(',') if depth == 0 => {
                parts.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

fn collect_named_tables(tokens: &[Token]) -> HashMap<String, Vec<Token>> {
    let mut tables = HashMap::new();
    for (index, token) in tokens.iter().enumerate() {
        if !matches!(token, Token::Ident(word) if ["let", "const", "static"].contains(&word.as_str()))
        {
            continue;
        }
        let mut at = index + 1;
        if tokens.get(at) == Some(&Token::Ident("mut".into())) {
            at += 1;
        }
        let Some(Token::Ident(name)) = tokens.get(at) else {
            continue;
        };
        let Some(equals) = tokens[at..]
            .iter()
            .take(40)
            .position(|token| *token == Token::Punct('='))
            .map(|offset| at + offset + 1)
        else {
            continue;
        };
        let mut start = equals;
        while matches!(
            &tokens[start..],
            [Token::Punct('&'), ..] | [Token::Ident(_), Token::Punct('!'), ..]
        ) {
            start += if tokens[start] == Token::Punct('&') {
                1
            } else {
                2
            };
        }
        if tokens.get(start) != Some(&Token::Punct('[')) {
            continue;
        }
        if let Some(end) = find_group_end(tokens, start) {
            tables
                .entry(name.clone())
                .or_insert_with(|| tokens[start + 1..end].to_vec());
        }
    }
    tables
}

fn bind_row(pattern: &[Token], row: &[Token]) -> Option<Vec<(String, Vec<Token>)>> {
    let pattern = pattern
        .strip_prefix(&[Token::Punct('&')])
        .unwrap_or(pattern);
    if let [Token::Ident(name)] = pattern {
        return Some(vec![(name.clone(), row.to_vec())]);
    }
    let inner = pattern
        .strip_prefix(&[Token::Punct('(')])?
        .strip_suffix(&[Token::Punct(')')])?;
    let row = row.strip_prefix(&[Token::Punct('&')]).unwrap_or(row);
    let cells = split_at_commas(
        row.strip_prefix(&[Token::Punct('(')])?
            .strip_suffix(&[Token::Punct(')')])?,
    );
    let mut bindings = Vec::new();
    for (part, cell) in split_at_commas(inner).into_iter().zip(cells) {
        if let [Token::Ident(name)] = part {
            bindings.push((name.clone(), cell.to_vec()));
        }
    }
    Some(bindings)
}

fn substitute(body: &[Token], bindings: &[(String, Vec<Token>)]) -> Vec<Token> {
    let mut result = Vec::with_capacity(body.len());
    for (index, token) in body.iter().enumerate() {
        let is_field = index > 0 && body[index - 1] == Token::Punct('.');
        match token {
            Token::Ident(name) if !is_field && bindings.iter().any(|(bound, _)| bound == name) => {
                let cell = bindings.iter().find(|(bound, _)| bound == name);
                result.extend(cell.into_iter().flat_map(|(_, cell)| cell.clone()));
            }
            other => result.push(other.clone()),
        }
    }
    result
}

fn find_mutated_tables(tokens: &[Token], tables: &HashMap<String, Vec<Token>>) -> Vec<String> {
    let mut names: Vec<String> = tables
        .iter()
        .filter(|(_, rows)| rows.iter().any(|token| matches!(token, Token::Str(_))))
        .map(|(name, _)| name)
        .filter(|name| {
            let is_looped = tokens.windows(3).any(|window| match window {
                [
                    Token::Ident(keyword),
                    Token::Punct('&'),
                    Token::Ident(found),
                ]
                | [Token::Ident(keyword), Token::Ident(found), _] => {
                    keyword == "in" && found == *name
                }
                _ => false,
            });
            let is_mutated = tokens.windows(4).any(|window| match window {
                [
                    Token::Ident(found),
                    Token::Punct('.'),
                    Token::Ident(method),
                    Token::Punct('('),
                ] => found == *name && MUTATING_METHODS.contains(&method.as_str()),
                _ => false,
            });
            is_looped && is_mutated
        })
        .cloned()
        .collect();
    names.sort();
    names
}

fn expand_tables(mut tokens: Vec<Token>) -> (Vec<Token>, Vec<String>) {
    let mut mutated = Vec::new();
    for pass in 0..MAX_EXPANSION_PASSES {
        let tables = collect_named_tables(&tokens);
        if pass == 0 {
            mutated = find_mutated_tables(&tokens, &tables);
        }
        let mut expanded = Vec::with_capacity(tokens.len());
        let mut is_changed = false;
        let mut index = 0;
        while index < tokens.len() {
            let Some((end, replacement)) = expand_at(&tokens, index, &tables) else {
                expanded.push(tokens[index].clone());
                index += 1;
                continue;
            };
            expanded.extend(replacement);
            index = end;
            is_changed = true;
        }
        tokens = expanded;
        if !is_changed {
            break;
        }
    }
    (tokens, mutated)
}

fn expand_at(
    tokens: &[Token],
    at: usize,
    tables: &HashMap<String, Vec<Token>>,
) -> Option<(usize, Vec<Token>)> {
    let find_rows = |expression: &[Token]| -> Option<Vec<Token>> {
        let mut expression = expression;
        while let [
            rest @ ..,
            Token::Punct('.'),
            Token::Ident(call),
            Token::Punct('('),
            Token::Punct(')'),
        ] = expression
            && ITERATOR_METHODS.contains(&call.as_str())
        {
            expression = rest;
        }
        let expression = expression
            .strip_prefix(&[Token::Punct('&')])
            .unwrap_or(expression);
        match expression {
            [Token::Punct('['), inner @ .., Token::Punct(']')] => Some(inner.to_vec()),
            [Token::Ident(name)] => tables.get(name).cloned(),
            _ => None,
        }
    };
    if tokens[at] == Token::Ident("for".into()) {
        let keyword = tokens[at + 1..]
            .iter()
            .position(|token| *token == Token::Ident("in".into()))?
            + at
            + 1;
        let open = (keyword..tokens.len()).find(|&index| tokens[index] == Token::Punct('{'))?;
        let rows = find_rows(&tokens[keyword + 1..open])?;
        let close = find_group_end(tokens, open)?;
        let mut replacement = Vec::new();
        for row in split_at_commas(&rows) {
            let Some(bindings) = bind_row(&tokens[at + 1..keyword], row) else {
                continue;
            };
            replacement.extend(substitute(&tokens[open..=close], &bindings));
        }
        return Some((close + 1, replacement));
    }
    if tokens[at] == Token::Punct('[')
        && let Some(close) = find_group_end(tokens, at)
        && let [Token::Punct('.'), rest @ ..] = &tokens[close + 1..]
    {
        let mut rest = rest;
        let mut next = close + 2;
        while let [
            Token::Ident(call),
            Token::Punct('('),
            Token::Punct(')'),
            Token::Punct('.'),
            after @ ..,
        ] = rest
            && ITERATOR_METHODS.contains(&call.as_str())
        {
            rest = after;
            next += 4;
        }
        let [Token::Ident(map), Token::Punct('('), Token::Punct('|'), ..] = rest else {
            return None;
        };
        if map != "map" {
            return None;
        }
        let parameters = next + 3;
        let bar = (parameters..tokens.len()).find(|&index| tokens[index] == Token::Punct('|'))?;
        let end = find_group_end(tokens, next + 1)?;
        let mut replacement = Vec::new();
        for row in split_at_commas(&tokens[at + 1..close]) {
            let Some(bindings) = bind_row(&tokens[parameters..bar], row) else {
                continue;
            };
            replacement.extend(substitute(&tokens[bar + 1..end], &bindings));
        }
        return Some((end + 1, replacement));
    }
    None
}

fn struct_literal_at(tokens: &[Token], at: usize) -> Option<Vec<(String, String)>> {
    let Token::Ident(name) = &tokens[at] else {
        return None;
    };
    if !name.starts_with(|c: char| c.is_ascii_uppercase())
        || tokens.get(at + 1) != Some(&Token::Punct('{'))
    {
        return None;
    }
    let mut fields = Vec::new();
    let mut depth = 0;
    for index in at + 1..tokens.len() {
        match &tokens[index] {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(fields);
                }
            }
            Token::Ident(field) if depth == 1 => {
                if let (Some(Token::Punct(':')), Some(Token::Str(value)), Some(after)) = (
                    tokens.get(index + 1),
                    tokens.get(index + 2),
                    tokens.get(index + 3),
                ) && matches!(after, Token::Punct(',' | '}'))
                    && tokens.get(index.wrapping_sub(1)) != Some(&Token::Punct(':'))
                {
                    fields.push((field.clone(), value.clone()));
                }
            }
            _ => {}
        }
    }
    None
}

fn struct_settings(fields: &[(String, String)], path: Vec<String>) -> Vec<Found> {
    let text = |value: &str| title(&[Token::Str(value.to_owned())]);
    let Some(group) = fields
        .iter()
        .find(|(field, _)| field == "title")
        .and_then(|(_, value)| text(value))
    else {
        return Vec::new();
    };
    let inner: Vec<String> = path.iter().cloned().chain([group.clone()]).collect();
    let mut results = vec![Found { path, title: group }];
    results.extend(
        fields
            .iter()
            .filter(|(field, _)| field.ends_with("_text"))
            .filter_map(|(_, value)| text(value))
            .map(|title| Found {
                path: inner.clone(),
                title,
            }),
    );
    results
}

fn enclosing_container(
    tokens: &[Token],
    at: usize,
    containers: &HashMap<String, Container>,
) -> Option<String> {
    let mut depth = 0;
    for token in tokens[..at].iter().rev() {
        match token {
            Token::Punct(')' | ']') => depth += 1,
            Token::Punct('(' | '[') => depth -= 1,
            Token::Punct(';' | '{' | '}') if depth <= 0 => return None,
            Token::Ident(name) if depth <= 0 && containers.contains_key(name) => {
                return Some(name.clone());
            }
            _ => {}
        }
    }
    None
}

fn bind(tokens: &[Token], at: usize, containers: &mut HashMap<String, Container>) {
    let mut index = at + 1;
    if tokens.get(index) == Some(&Token::Ident("mut".into())) {
        index += 1;
    }
    if tokens.get(index) == Some(&Token::Punct('(')) {
        index += 1;
    }
    let Some(Token::Ident(name)) = tokens.get(index) else {
        return;
    };
    let Some(equals) = tokens[index..]
        .iter()
        .position(|token| *token == Token::Punct('='))
        .map(|offset| index + offset)
    else {
        return;
    };
    let Some((call, arguments)) = (equals + 1..tokens.len())
        .take_while(|&at| tokens[at] != Token::Punct(';'))
        .find_map(|at| call_at(tokens, at).map(|(call, arguments)| (at, call, arguments)))
        .map(|(_, call, arguments)| (call, arguments))
    else {
        return;
    };
    let parent_of = |arguments: &[&[Token]], containers: &HashMap<String, Container>| {
        arguments
            .iter()
            .filter_map(|argument| container_name(argument))
            .find(|name| containers.contains_key(name))
    };
    let container = if SECTIONS.contains(&call) {
        Container {
            title: arguments.get(1).and_then(|title| literal(title)),
            parent: None,
        }
    } else if SUBSECTIONS.contains(&call) {
        Container {
            title: arguments.get(1).and_then(|title| literal(title)),
            parent: arguments.first().and_then(|parent| container_name(parent)),
        }
    } else if let Some(parent) = parent_of(&arguments, containers) {
        Container {
            title: None,
            parent: Some(parent),
        }
    } else {
        containers.remove(name);
        return;
    };
    containers.insert(name.clone(), container);
}

fn path_of(containers: &HashMap<String, Container>, name: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = Some(name.to_owned());
    let mut steps = 0;
    while let Some(name) = current {
        let Some(container) = containers.get(&name) else {
            break;
        };
        if let Some(title) = container.title.as_ref().filter(|title| !title.is_empty()) {
            path.insert(0, title.clone());
        }
        current = container.parent.clone();
        steps += 1;
        if steps > 16 {
            break;
        }
    }
    path
}

fn call_at(tokens: &[Token], at: usize) -> Option<(&str, Vec<&[Token]>)> {
    let Token::Ident(name) = &tokens[at] else {
        return None;
    };
    if tokens.get(at + 1) != Some(&Token::Punct('(')) {
        return None;
    }
    let mut arguments = Vec::new();
    let mut depth = 0;
    let mut start = at + 2;
    for index in at + 1..tokens.len() {
        match tokens[index] {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    if start < index {
                        arguments.push(&tokens[start..index]);
                    }
                    return Some((name.as_str(), arguments));
                }
            }
            Token::Punct(',') if depth == 1 => {
                arguments.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    None
}

fn literal(argument: &[Token]) -> Option<String> {
    match argument {
        [Token::Str(text)] | [Token::Punct('&'), Token::Str(text)] => Some(text.clone()),
        _ => None,
    }
}

fn title(argument: &[Token]) -> Option<String> {
    let text = literal(argument).or_else(|| shell_format(argument))?;
    let first = text.chars().next()?;
    (first.is_uppercase() || text.contains(' ')).then_some(text)
}

fn shell_format(argument: &[Token]) -> Option<String> {
    let [
        Token::Punct('&'),
        Token::Ident(format),
        Token::Punct('('),
        Token::Str(text),
        Token::Punct(','),
        rest @ ..,
    ] = argument
    else {
        return None;
    };
    let shell_name = [
        Token::Punct('&'),
        Token::Punct('['),
        Token::Ident("shell".into()),
        Token::Punct(':'),
        Token::Punct(':'),
        Token::Ident("name".into()),
        Token::Punct('('),
        Token::Punct(')'),
        Token::Punct(']'),
        Token::Punct(')'),
    ];
    (format == "trf" && rest == shell_name && text.matches("%1").count() == 1).then(|| text.clone())
}

fn strip_translation_calls(tokens: Vec<Token>) -> Vec<Token> {
    let mut plain = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while index < tokens.len() {
        if let [
            Token::Ident(call),
            Token::Punct('('),
            Token::Str(text),
            Token::Punct(')'),
            ..,
        ] = &tokens[index..]
            && call == "tr"
        {
            plain.push(Token::Str(text.clone()));
            index += 4;
            continue;
        }
        if let [
            Token::Ident(call),
            Token::Punct('('),
            Token::Ident(name),
            Token::Punct(')'),
            ..,
        ] = &tokens[index..]
            && call == "tr"
        {
            plain.push(Token::Translated(name.clone()));
            index += 4;
            continue;
        }
        plain.push(tokens[index].clone());
        index += 1;
    }
    plain
}

fn container_name(argument: &[Token]) -> Option<String> {
    match argument {
        [Token::Ident(name)] | [Token::Punct('&'), Token::Ident(name)] => Some(name.clone()),
        _ => None,
    }
}

fn tokenize(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        let next = chars.get(index + 1).copied();
        if c.is_whitespace() {
            index += 1;
        } else if c == '/' && next == Some('/') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while index < chars.len() {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    depth += 1;
                    index += 2;
                } else if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    depth -= 1;
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
        } else if c == '"' {
            let (text, end) = read_quoted(&chars, index + 1);
            tokens.push(Token::Str(text));
            index = end;
        } else if (c == 'r' || c == 'b') && raw_start(&chars, index).is_some() {
            let (hashes, open) = raw_start(&chars, index).unwrap_or((0, index));
            let mut end = open + 1;
            let mut text = String::new();
            while end < chars.len() {
                if chars[end] == '"' && (1..=hashes).all(|n| chars.get(end + n) == Some(&'#')) {
                    break;
                }
                text.push(chars[end]);
                end += 1;
            }
            tokens.push(Token::Str(text));
            index = end + 1 + hashes;
        } else if c == 'b' && next == Some('"') {
            let (text, end) = read_quoted(&chars, index + 2);
            tokens.push(Token::Str(text));
            index = end;
        } else if c == '\'' {
            if next == Some('\\') {
                index += 2;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                index += 1;
            } else if chars.get(index + 2) == Some(&'\'') {
                index += 3;
            } else {
                index += 1;
                while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_')
                {
                    index += 1;
                }
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            tokens.push(Token::Ident(chars[start..index].iter().collect()));
        } else {
            tokens.push(Token::Punct(c));
            index += 1;
        }
    }
    tokens
}

fn raw_start(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let mut index = at;
    if chars.get(index) == Some(&'b') {
        index += 1;
    }
    if chars.get(index) != Some(&'r') {
        return None;
    }
    index += 1;
    let mut hashes = 0;
    while chars.get(index) == Some(&'#') {
        hashes += 1;
        index += 1;
    }
    (chars.get(index) == Some(&'"')).then_some((hashes, index))
}

fn read_quoted(chars: &[char], from: usize) -> (String, usize) {
    let mut text = String::new();
    let mut index = from;
    while index < chars.len() && chars[index] != '"' {
        if chars[index] != '\\' {
            text.push(chars[index]);
            index += 1;
            continue;
        }
        index += 1;
        match chars.get(index) {
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('u') => {
                let close_offset = chars[index..].iter().position(|&c| c == '}').unwrap_or(0);
                let hex: String = chars[index + 2..index + close_offset].iter().collect();
                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    text.push(c);
                }
                index += close_offset;
            }
            Some('\n') => {
                while chars.get(index + 1).is_some_and(|c| c.is_whitespace()) {
                    index += 1;
                }
            }
            Some(&other) => text.push(other),
            None => {}
        }
        index += 1;
    }
    (text, index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(path: &[&str], title: &str) -> Found {
        Found {
            path: path.iter().map(|part| (*part).to_owned()).collect(),
            title: title.to_owned(),
        }
    }

    #[test]
    fn controls_are_placed_under_their_section_and_subsection() {
        let source = r#"
            pub fn build(context: &Context) -> Rc<Page> {
                // page.config_switch(&main, "x", "Commented out", "/x", true);
                let main = page.section("lock", &tr("Screen"));
                let blurred = page.subsection(&main, "Style: Blurred", "");
                page.config_switch(&blurred, "blur_on", &tr("Enable blur"), BLUR, true);
                let (radius_row, radius) = page.config_spin(&blurred, "", "Blur radius", "/r", 100, (0, 300), 10);
                let row = page.row(&blurred);
                hyprrows::switch(&page, &row, &options, "blur_on", "Behind windows", "decoration:blur:enabled");
                hyprrows::spin(&page, &row, &options, &spin("blur_circular", "Passes", 1));
                option_switch(&page, &blurred, &options, ("animation", tr("Reduced motion")), |o| true);
                idle_timeout_row(&page, &main, &options, &IdleTimeout {
                    what: "lock",
                    title: "Automatic Screen Lock",
                    tip: "Locks the session after a period of inactivity",
                    switch_icon: "lock_clock",
                    switch_text: "Lock the session",
                    fallback_minutes: 30,
                });
                page.config_switch(&main, "water_drop", &trf("Use Hyprlock (instead of %1)", &[shell::name()]), "/h", false);
                page.selection(&main, vec![choice("Top", "vertical_align_top", "top")], "/p", Value::Null, |_| {});
                let (content, _) = page.unkept_subsection(&main, &group.label, "");
                page.config_switch(&content, "check", "Inside a named group", "/g", false);
            }
        "#;
        assert_eq!(
            settings(source),
            vec![
                setting(&[], "Screen"),
                setting(&["Screen"], "Style: Blurred"),
                setting(&["Screen", "Style: Blurred"], "Enable blur"),
                setting(&["Screen", "Style: Blurred"], "Blur radius"),
                setting(&["Screen", "Style: Blurred"], "Behind windows"),
                setting(&["Screen", "Style: Blurred"], "Passes"),
                setting(&["Screen", "Style: Blurred"], "Reduced motion"),
                setting(&["Screen"], "Automatic Screen Lock"),
                setting(&["Screen", "Automatic Screen Lock"], "Lock the session"),
                setting(&["Screen"], "Use Hyprlock (instead of %1)"),
                setting(&["Screen"], "Inside a named group"),
            ]
        );
    }

    #[test]
    fn strings_keep_their_escapes_and_lifetimes_are_not_quotes() {
        let source =
            r#"fn f<'a>(x: &'a str) { page.switch(&p, "info", "Show \"Locked\" text", |_| {}); }"#;
        assert_eq!(settings(source), vec![setting(&[], "Show \"Locked\" text")]);
    }

    #[test]
    fn titles_taken_from_tables_are_found_in_table_order() {
        let source = r#"
            const NAMES: [(&str, &str); 2] = [("Alpha", "a"), ("Beta", "b")];
            pub fn build() {
                let main = page.section("lock", &tr("Main"));
                for (icon, label, pointer) in [("one", "First", "/a"), ("two", "Second", "/b")] {
                    page.config_switch(&main, icon, &tr(label), pointer, true);
                }
                let rows = [[("three", "Third")], [("four", "Fourth")]];
                for items in rows {
                    for &(icon, label) in items {
                        page.config_switch(&main, icon, &tr(label), "/c", true);
                    }
                }
                let sliders = [("five", "Fifth", "/e")]
                    .into_iter()
                    .map(|(icon, label, pointer)| page.config_switch(&main, icon, &tr(label), pointer, true))
                    .collect();
                for (name, _) in NAMES {
                    font_label(&main, &tr(name));
                }
                page.link_row(&main, "link", &tr("Opens a subpage"), "", context.subpage_opener("x"));
            }
        "#;
        let mut expected = vec![setting(&[], "Main")];
        expected.extend(
            [
                "First",
                "Second",
                "Third",
                "Fourth",
                "Fifth",
                "Alpha",
                "Beta",
                "Opens a subpage",
            ]
            .map(|title| setting(&["Main"], title)),
        );
        assert_eq!(settings(source), expected);
        assert!(find_unresolved_titles(source).is_empty());
    }

    #[test]
    fn a_table_changed_elsewhere_is_unresolved() {
        let source = r#"
            pub fn build() {
                let mut apps = vec![("one", "First")];
                apps.push(("two", "Second"));
                for (icon, label) in apps {
                    page.config_switch(&main, icon, &tr(label), "/a", true);
                }
            }
        "#;
        assert_eq!(find_unresolved_titles(source), ["apps"]);
    }

    #[test]
    fn a_title_from_an_unknown_name_is_unresolved() {
        let source = r#"
            fn row(page: &Page, icon: &str, label: &str) {
                page.switch(&parent, "bolt", &tr(label), |_| {});
                page.notice(&parent, "info", &tr(NO_SERVER));
            }
        "#;
        assert_eq!(find_unresolved_titles(source), ["label"]);
    }
}
