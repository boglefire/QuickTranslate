//! Translation direction: Korean source goes to the foreign language,
//! everything else goes to Korean.

pub fn is_korean(text: &str) -> bool {
    let mut hangul = 0usize;
    let mut letters = 0usize;
    for ch in text.chars() {
        if is_hangul(ch) {
            hangul += 1;
            letters += 1;
        } else if ch.is_alphabetic() {
            letters += 1;
        }
    }
    letters > 0 && hangul * 2 >= letters
}

fn is_hangul(ch: char) -> bool {
    matches!(ch, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}')
}

pub fn language_name(code: &str) -> &'static str {
    match code {
        "ko" => "Korean",
        "en" => "English",
        "ja" => "Japanese",
        "zh" => "Simplified Chinese",
        "zh-TW" => "Traditional Chinese",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "vi" => "Vietnamese",
        _ => "English",
    }
}

pub fn language_label(code: &str) -> &'static str {
    match code {
        "ko" => "한국어",
        "en" => "English",
        "ja" => "日本語",
        "zh" => "简体中文",
        "zh-TW" => "繁體中文",
        "de" => "Deutsch",
        "fr" => "Français",
        "es" => "Español",
        "vi" => "Tiếng Việt",
        _ => "English",
    }
}

/// Target language code for this text.
pub fn target_for(text: &str, foreign: &str) -> String {
    if is_korean(text) {
        foreign.to_string()
    } else {
        "ko".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_direction() {
        assert_eq!(target_for("Hello world", "en"), "ko");
        assert_eq!(target_for("こんにちは、世界", "en"), "ko");
        assert_eq!(target_for("안녕하세요 반갑습니다", "en"), "en");
        assert_eq!(target_for("이 API는 JSON을 반환합니다", "ja"), "ja");
        assert_eq!(target_for("The 서버 returned an error code", "en"), "ko");
        assert_eq!(target_for("12345 !!!", "en"), "ko");
    }
}
