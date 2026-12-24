use percent_encoding::percent_decode_str;

/// Turns text into a form for searching: lower case, without accents.
///
/// All four Turkish letters I, ı, İ and i become `i`, so that both "ISPARTA" and "ısparta" are
/// found, whichever keyboard the person has.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            // Accents that stand on their own, also the dot that lower case of İ leaves behind.
            '\u{300}'..='\u{36f}' => continue,
            'ı' | 'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
            'ş' | 'ś' | 'ŝ' | 'š' | 'ș' => 's',
            'ğ' | 'ĝ' | 'ġ' | 'ģ' => 'g',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ü' | 'ù' | 'ú' | 'û' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ə' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' | 'ĺ' | 'ļ' | 'ľ' => 'l',
            'ď' | 'đ' => 'd',
            'ŕ' | 'ř' => 'r',
            'ţ' | 'ť' | 'ț' => 't',
            'ß' => {
                out.push('s');
                's'
            }
            'æ' => {
                out.push('a');
                'e'
            }
            other => other,
        };
        out.push(plain);
    }
    out
}

/// The folded address, without the parts that nobody types: `https://` and `www.`.
/// `%C4%B0` and the like are decoded, so that Turkish words in addresses are found.
pub fn fold_address(url: &str) -> String {
    let text = percent_decode_str(url).decode_utf8_lossy();
    without_prefix(&fold(&text)).to_owned()
}

fn without_prefix(text: &str) -> &str {
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    text.strip_prefix("www.").unwrap_or(text)
}

/// Words asked for at once. More are ignored.
pub const WORDS: usize = 6;

/// The folded words of a search. Unused places are empty, which matches everything in SQL.
pub fn words(search: &str) -> [String; WORDS] {
    let folded = fold(search.trim());
    let mut words = without_prefix(&folded)
        .split_whitespace()
        .map(str::to_owned);
    std::array::from_fn(|_| words.next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_turkish_letters() {
        for word in ["ISPARTA", "ısparta", "İsparta", "isparta", "I\u{307}sparta"] {
            assert_eq!(fold(word), "isparta");
        }
        assert_eq!(fold("ŞİŞLİ Çağrı GÖĞÜS"), "sisli cagri gogus");
        assert_eq!(fold("Straße, Œuvre, 東京"), "strasse, œuvre, 東京");
    }

    #[test]
    fn folds_addresses() {
        assert_eq!(
            fold_address("https://www.tr.example.org/wiki/%C4%B0stanbul"),
            "tr.example.org/wiki/istanbul"
        );
        assert_eq!(fold_address("http://a.b/%FF%zz"), "a.b/\u{fffd}%zz");
        assert_eq!(words(" https://www.Örnek  a ")[..3], ["ornek", "a", ""]);
    }
}
