use crate::Secret;

const ALPHABET: &[u8] = b"cbdefghijklnrtuv";
const LETTER_COUNT: usize = 64;
const GROUP_SIZE: usize = 8;
const FORMATTED_LENGTH: usize = LETTER_COUNT + LETTER_COUNT / GROUP_SIZE - 1;

pub fn parse(text: &[u8]) -> Option<Secret> {
    let mut key = Secret::new(Vec::with_capacity(FORMATTED_LENGTH));
    let mut count = 0;
    for letter in text.trim_ascii().iter().filter(|byte| !is_separator(byte)) {
        let letter = letter.to_ascii_lowercase();
        if count == LETTER_COUNT || !ALPHABET.contains(&letter) {
            return None;
        }
        if count > 0 && count % GROUP_SIZE == 0 {
            key.push(b'-');
        }
        key.push(letter);
        count += 1;
    }
    (count == LETTER_COUNT).then_some(key)
}

fn is_separator(byte: &u8) -> bool {
    matches!(byte, b'-' | b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "cbdefghi-jklnrtuv-cbdefghi-jklnrtuv-cbdefghi-jklnrtuv-cbdefghi-jklnrtuv";

    #[test]
    fn a_key_is_accepted_in_any_spelling_and_normalized() {
        for text in [
            KEY.to_owned(),
            KEY.replace('-', ""),
            KEY.to_uppercase(),
            KEY.replace('-', " "),
            format!(" {KEY}\n"),
        ] {
            let key = parse(text.as_bytes()).map(|key| String::from_utf8(key.to_vec()).unwrap());
            assert_eq!(key.as_deref(), Some(KEY), "{text:?}");
        }
    }

    #[test]
    fn other_text_is_no_key() {
        for text in [
            "",
            "hunter2",
            &KEY[1..],
            &format!("{KEY}c"),
            &KEY.replace('c', "a"),
        ] {
            assert!(parse(text.as_bytes()).is_none(), "{text:?}");
        }
    }
}
