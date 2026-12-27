use super::*;

/// (chữ Unicode, byte VNI-Windows, byte TCVN3 hoặc `None` nếu TCVN3 không có mã riêng).
///
/// Chép từ bảng nguồn UniKey bằng script, độc lập với cách `vni_marked` ghép dấu.
#[rustfmt::skip]
const LETTERS: [(char, &[u8], Option<u8>); 134] = [
    ('Á', &[0x41, 0xD9], None),
    ('á', &[0x61, 0xF9], Some(0xB8)),
    ('À', &[0x41, 0xD8], None),
    ('à', &[0x61, 0xF8], Some(0xB5)),
    ('Ả', &[0x41, 0xDB], None),
    ('ả', &[0x61, 0xFB], Some(0xB6)),
    ('Ã', &[0x41, 0xD5], None),
    ('ã', &[0x61, 0xF5], Some(0xB7)),
    ('Ạ', &[0x41, 0xCF], None),
    ('ạ', &[0x61, 0xEF], Some(0xB9)),
    ('Â', &[0x41, 0xC2], Some(0xA2)),
    ('â', &[0x61, 0xE2], Some(0xA9)),
    ('Ấ', &[0x41, 0xC1], None),
    ('ấ', &[0x61, 0xE1], Some(0xCA)),
    ('Ầ', &[0x41, 0xC0], None),
    ('ầ', &[0x61, 0xE0], Some(0xC7)),
    ('Ẩ', &[0x41, 0xC5], None),
    ('ẩ', &[0x61, 0xE5], Some(0xC8)),
    ('Ẫ', &[0x41, 0xC3], None),
    ('ẫ', &[0x61, 0xE3], Some(0xC9)),
    ('Ậ', &[0x41, 0xC4], None),
    ('ậ', &[0x61, 0xE4], Some(0xCB)),
    ('Ă', &[0x41, 0xCA], Some(0xA1)),
    ('ă', &[0x61, 0xEA], Some(0xA8)),
    ('Ắ', &[0x41, 0xC9], None),
    ('ắ', &[0x61, 0xE9], Some(0xBE)),
    ('Ằ', &[0x41, 0xC8], None),
    ('ằ', &[0x61, 0xE8], Some(0xBB)),
    ('Ẳ', &[0x41, 0xDA], None),
    ('ẳ', &[0x61, 0xFA], Some(0xBC)),
    ('Ẵ', &[0x41, 0xDC], None),
    ('ẵ', &[0x61, 0xFC], Some(0xBD)),
    ('Ặ', &[0x41, 0xCB], None),
    ('ặ', &[0x61, 0xEB], Some(0xC6)),
    ('Đ', &[0xD1], Some(0xA7)),
    ('đ', &[0xF1], Some(0xAE)),
    ('É', &[0x45, 0xD9], None),
    ('é', &[0x65, 0xF9], Some(0xD0)),
    ('È', &[0x45, 0xD8], None),
    ('è', &[0x65, 0xF8], Some(0xCC)),
    ('Ẻ', &[0x45, 0xDB], None),
    ('ẻ', &[0x65, 0xFB], Some(0xCE)),
    ('Ẽ', &[0x45, 0xD5], None),
    ('ẽ', &[0x65, 0xF5], Some(0xCF)),
    ('Ẹ', &[0x45, 0xCF], None),
    ('ẹ', &[0x65, 0xEF], Some(0xD1)),
    ('Ê', &[0x45, 0xC2], Some(0xA3)),
    ('ê', &[0x65, 0xE2], Some(0xAA)),
    ('Ế', &[0x45, 0xC1], None),
    ('ế', &[0x65, 0xE1], Some(0xD5)),
    ('Ề', &[0x45, 0xC0], None),
    ('ề', &[0x65, 0xE0], Some(0xD2)),
    ('Ể', &[0x45, 0xC5], None),
    ('ể', &[0x65, 0xE5], Some(0xD3)),
    ('Ễ', &[0x45, 0xC3], None),
    ('ễ', &[0x65, 0xE3], Some(0xD4)),
    ('Ệ', &[0x45, 0xC4], None),
    ('ệ', &[0x65, 0xE4], Some(0xD6)),
    ('Í', &[0xCD], None),
    ('í', &[0xED], Some(0xDD)),
    ('Ì', &[0xCC], None),
    ('ì', &[0xEC], Some(0xD7)),
    ('Ỉ', &[0xC6], None),
    ('ỉ', &[0xE6], Some(0xD8)),
    ('Ĩ', &[0xD3], None),
    ('ĩ', &[0xF3], Some(0xDC)),
    ('Ị', &[0xD2], None),
    ('ị', &[0xF2], Some(0xDE)),
    ('Ó', &[0x4F, 0xD9], None),
    ('ó', &[0x6F, 0xF9], Some(0xE3)),
    ('Ò', &[0x4F, 0xD8], None),
    ('ò', &[0x6F, 0xF8], Some(0xDF)),
    ('Ỏ', &[0x4F, 0xDB], None),
    ('ỏ', &[0x6F, 0xFB], Some(0xE1)),
    ('Õ', &[0x4F, 0xD5], None),
    ('õ', &[0x6F, 0xF5], Some(0xE2)),
    ('Ọ', &[0x4F, 0xCF], None),
    ('ọ', &[0x6F, 0xEF], Some(0xE4)),
    ('Ô', &[0x4F, 0xC2], Some(0xA4)),
    ('ô', &[0x6F, 0xE2], Some(0xAB)),
    ('Ố', &[0x4F, 0xC1], None),
    ('ố', &[0x6F, 0xE1], Some(0xE8)),
    ('Ồ', &[0x4F, 0xC0], None),
    ('ồ', &[0x6F, 0xE0], Some(0xE5)),
    ('Ổ', &[0x4F, 0xC5], None),
    ('ổ', &[0x6F, 0xE5], Some(0xE6)),
    ('Ỗ', &[0x4F, 0xC3], None),
    ('ỗ', &[0x6F, 0xE3], Some(0xE7)),
    ('Ộ', &[0x4F, 0xC4], None),
    ('ộ', &[0x6F, 0xE4], Some(0xE9)),
    ('Ơ', &[0xD4], Some(0xA5)),
    ('ơ', &[0xF4], Some(0xAC)),
    ('Ớ', &[0xD4, 0xD9], None),
    ('ớ', &[0xF4, 0xF9], Some(0xED)),
    ('Ờ', &[0xD4, 0xD8], None),
    ('ờ', &[0xF4, 0xF8], Some(0xEA)),
    ('Ở', &[0xD4, 0xDB], None),
    ('ở', &[0xF4, 0xFB], Some(0xEB)),
    ('Ỡ', &[0xD4, 0xD5], None),
    ('ỡ', &[0xF4, 0xF5], Some(0xEC)),
    ('Ợ', &[0xD4, 0xCF], None),
    ('ợ', &[0xF4, 0xEF], Some(0xEE)),
    ('Ú', &[0x55, 0xD9], None),
    ('ú', &[0x75, 0xF9], Some(0xF3)),
    ('Ù', &[0x55, 0xD8], None),
    ('ù', &[0x75, 0xF8], Some(0xEF)),
    ('Ủ', &[0x55, 0xDB], None),
    ('ủ', &[0x75, 0xFB], Some(0xF1)),
    ('Ũ', &[0x55, 0xD5], None),
    ('ũ', &[0x75, 0xF5], Some(0xF2)),
    ('Ụ', &[0x55, 0xCF], None),
    ('ụ', &[0x75, 0xEF], Some(0xF4)),
    ('Ư', &[0xD6], Some(0xA6)),
    ('ư', &[0xF6], Some(0xAD)),
    ('Ứ', &[0xD6, 0xD9], None),
    ('ứ', &[0xF6, 0xF9], Some(0xF8)),
    ('Ừ', &[0xD6, 0xD8], None),
    ('ừ', &[0xF6, 0xF8], Some(0xF5)),
    ('Ử', &[0xD6, 0xDB], None),
    ('ử', &[0xF6, 0xFB], Some(0xF6)),
    ('Ữ', &[0xD6, 0xD5], None),
    ('ữ', &[0xF6, 0xF5], Some(0xF7)),
    ('Ự', &[0xD6, 0xCF], None),
    ('ự', &[0xF6, 0xEF], Some(0xF9)),
    ('Ý', &[0x59, 0xD9], None),
    ('ý', &[0x79, 0xF9], Some(0xFD)),
    ('Ỳ', &[0x59, 0xD8], None),
    ('ỳ', &[0x79, 0xF8], Some(0xFA)),
    ('Ỷ', &[0x59, 0xDB], None),
    ('ỷ', &[0x79, 0xFB], Some(0xFB)),
    ('Ỹ', &[0x59, 0xD5], None),
    ('ỹ', &[0x79, 0xF5], Some(0xFC)),
    ('Ỵ', &[0xCE], None),
    ('ỵ', &[0xEE], Some(0xFE)),
];

const VNI: LegacyEncoding = LegacyEncoding::Vni;
const TCVN3: LegacyEncoding = LegacyEncoding::Tcvn3;

/// Byte -> ký tự như khi dán: Windows-1252, hoặc C1 cho vùng 0x80–0x9F.
fn as_pasted(bytes: &[u8], c1: bool) -> String {
    bytes
        .iter()
        .map(|&b| {
            let c = char::from(b);
            if c1 { c } else { c1_to_cp1252(c) }
        })
        .collect()
}

fn encode(text: &str, encoding: LegacyEncoding) -> Vec<u8> {
    let mut bytes = Vec::new();
    for c in text.chars() {
        let punctuation = (0x80..=0x9F).find(|&b| c1_to_cp1252(char::from(b)) == c);
        match LETTERS.iter().find(|(letter, ..)| *letter == c) {
            Some((_, vni, _)) if encoding == VNI => bytes.extend_from_slice(vni),
            Some((_, _, tcvn3)) => bytes.push(tcvn3.expect("TCVN3 không có mã riêng")),
            None => bytes.push(punctuation.unwrap_or_else(|| u8::try_from(c).unwrap())),
        }
    }
    bytes
}

#[test]
fn table_covers_every_accented_vietnamese_letter() {
    let mut expected = HashSet::from(['đ', 'Đ']);
    for base in "aăâeêioôơuưy".chars() {
        for tone in ["", "\u{301}", "\u{300}", "\u{309}", "\u{303}", "\u{323}"] {
            let lower: String = format!("{base}{tone}").nfc().collect();
            expected.extend(format!("{lower}{}", lower.to_uppercase()).chars());
        }
    }
    expected.retain(|c| !c.is_ascii());
    let listed: HashSet<char> = LETTERS.iter().map(|(letter, ..)| *letter).collect();
    assert_eq!(listed.len(), 134);
    assert_eq!(listed, expected);
}

#[test]
fn vni_round_trips_every_letter() {
    for (letter, bytes, _) in LETTERS {
        for c1 in [false, true] {
            // Có chữ thường ở hai bên để chắc rằng dấu không dính nhầm sang chữ kề.
            let mut framed = vec![b'n'];
            framed.extend_from_slice(bytes);
            framed.push(b'n');
            assert_eq!(
                convert_vni_to_unicode(&as_pasted(&framed, c1)),
                format!("n{letter}n")
            );
        }
    }
}

#[test]
fn tcvn3_round_trips_every_letter_it_can_represent() {
    let mut without_code = 0;
    for (letter, _, byte) in LETTERS {
        match byte {
            Some(byte) => {
                let pasted = as_pasted(&[b'n', byte, b'n'], false);
                assert_eq!(convert_tcvn3_to_unicode(&pasted), format!("n{letter}n"));
            }
            None => {
                without_code += 1;
                // Chữ hoa mang thanh dùng chung mã với chữ thường, và chữ thường đó phải có mã.
                let lower = letter.to_lowercase().next().unwrap();
                assert!(letter.is_uppercase());
                assert!(
                    LETTERS
                        .iter()
                        .any(|(other, _, byte)| *other == lower && byte.is_some())
                );
            }
        }
    }
    assert_eq!(without_code, 60);
}

#[test]
fn converts_known_vni_samples() {
    let samples = [
        (
            "Coäng hoøa xaõ hoäi chuû nghóa Vieät Nam",
            "Cộng hòa xã hội chủ nghĩa Việt Nam",
        ),
        (
            "COÄNG HOØA XAÕ HOÄI CHUÛ NGHÓA VIEÄT NAM",
            "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM",
        ),
        (
            "Ñoäc laäp - Töï do - Haïnh phuùc",
            "Độc lập - Tự do - Hạnh phúc",
        ),
        ("Thaønh phoá Hoà Chí Minh", "Thành phố Hồ Chí Minh"),
        (
            "ngöôøi Vieät duøng tieáng Vieät",
            "người Việt dùng tiếng Việt",
        ),
        ("kyõ thuaät", "kỹ thuật"),
        ("thò tröôøng", "thị trường"),
        ("æ, î, yï", "ỉ, ỵ, ỵ"),
        ("Aù Aâu", "Á Âu"),
    ];
    for (legacy, expected) in samples {
        assert_eq!(convert_vni_to_unicode(legacy), expected);
    }
}

#[test]
fn converts_known_tcvn3_samples() {
    let samples = [
        (
            "Céng hßa x· héi chñ nghÜa ViÖt Nam",
            "Cộng hòa xã hội chủ nghĩa Việt Nam",
        ),
        ("§éc lËp - Tù do - H¹nh phóc", "Độc lập - Tự do - Hạnh phúc"),
        ("Thµnh phè Hå ChÝ Minh", "Thành phố Hồ Chí Minh"),
        (
            "ng\u{AD}êi ViÖt dïng tiÕng ViÖt",
            "người Việt dùng tiếng Việt",
        ),
        ("kü thuËt", "kỹ thuật"),
        ("¡n qu¶ nhí kÎ trång c©y", "Ăn quả nhớ kẻ trồng cây"),
        ("CéNG HßA", "CộNG HòA"),
    ];
    for (legacy, expected) in samples {
        assert_eq!(convert_tcvn3_to_unicode(legacy), expected);
    }
}

#[test]
fn c1_punctuation_becomes_windows_1252_punctuation() {
    let expected = "“Việt Nam” – ‘độc lập’…";
    for encoding in [VNI, TCVN3] {
        let bytes = encode(expected, encoding);
        let c1 = as_pasted(&bytes, true);
        let cp1252 = as_pasted(&bytes, false);
        assert_ne!(c1, cp1252);
        assert_eq!(encoding.convert(&c1), expected);
        assert_eq!(encoding.convert(&cp1252), expected);
        assert_eq!(detect_legacy_encoding(&c1), Some(encoding));
        assert_eq!(detect_legacy_encoding(&cp1252), Some(encoding));
    }
}

#[test]
fn output_is_nfc_and_decomposed_input_is_accepted() {
    let decomposed: String = "Coäng hoøa".nfd().collect();
    assert_ne!(decomposed, "Coäng hoøa");
    let output = convert_vni_to_unicode(&decomposed);
    assert_eq!(output, "Cộng hòa");
    assert!(unicode_normalization::is_nfc(&output));
}

#[test]
fn unrelated_characters_pass_through() {
    let text = "ASCII 123 \t\r\n 漢字 🙂";
    assert_eq!(convert_vni_to_unicode(text), text);
    assert_eq!(convert_tcvn3_to_unicode(text), text);
    // Byte dấu VNI đứng sau phụ âm hoặc ở đầu chuỗi không ghép với chữ nào.
    assert_eq!(convert_vni_to_unicode("ùbä"), "ùbä");
    assert_eq!(convert_vni_to_unicode(""), "");
}

const VIETNAMESE: [&str; 8] = [
    "Cộng hòa xã hội chủ nghĩa Việt Nam",
    "Độc lập - Tự do - Hạnh phúc",
    "Tất cả mọi người đều sinh ra có quyền bình đẳng.",
    "Trăm năm trong cõi người ta, chữ tài chữ mệnh khéo là ghét nhau.",
    "Hợp đồng số 15/2005 được lập thành hai bản, mỗi bên giữ một bản.",
    "Ăn quả nhớ kẻ trồng cây",
    "Việt Nam",
    "Báo cáo gửi qua email cho công ty Microsoft trước ngày mai",
];

#[test]
fn detects_legacy_text() {
    for text in VIETNAMESE {
        for encoding in [VNI, TCVN3] {
            let pasted = as_pasted(&encode(text, encoding), false);
            assert_eq!(encoding.convert(&pasted), text);
            assert_eq!(detect_legacy_encoding(&pasted), Some(encoding), "{pasted}");
        }
    }
    let samples = [
        ("COÄNG HOØA XAÕ HOÄI CHUÛ NGHÓA VIEÄT NAM", VNI),
        ("Céng hßa x· héi chñ nghÜa ViÖt Nam", TCVN3),
        ("NghÞ ®Þnh sè 15/2005/N§-CP cña ChÝnh phñ", TCVN3),
        ("CéNG HßA X· HéI CHñ NGHÜA VIÖT NAM", TCVN3),
    ];
    for (text, encoding) in samples {
        assert_eq!(detect_legacy_encoding(text), Some(encoding), "{text}");
    }
}

#[test]
fn does_not_flag_ordinary_text() {
    let mut texts: Vec<String> = VIETNAMESE.iter().map(|t| (*t).to_owned()).collect();
    texts.extend(VIETNAMESE.iter().map(|t| t.nfd().collect()));
    texts.extend(
        [
            // Tiếng Việt chỉ gồm chữ cũng có trong Windows-1252.
            "nhà, cá, bò, tôi, cô, là, có",
            "Có lúa là có ăn",
            "Bà có nhà to",
            "cà phê",
            // Tiếng Pháp.
            "Où est la bibliothèque ? Elle est près de l'hôtel, à côté du château.",
            "L'été dernier, nous sommes allés à la plage où il faisait très chaud.",
            "Ça va être une soirée inoubliable, j'en suis sûr !",
            "Le garçon naïf a mangé une crème brûlée au goût exquis.",
            "Où va Thaï ?",
            "Il est né tôt, le thé dû",
            "« Où ? » dit Noël",
            // Tiếng Đức.
            "Größe und Schönheit können über Fußgänger nicht täuschen.",
            "Die Bäume blühen schön im März, und die Vögel singen fröhlich.",
            "Übung macht den Meister. Öl, Äpfel und Süßigkeiten gehören dazu.",
            "Straße",
            // Tiếng Anh.
            "The quick brown fox jumps over the lazy dog.",
            "A naïve café owner’s résumé — “touché”, she said.",
            "Windows® and Office™ © 2024 Microsoft Corporation",
            "The rate is £5 ± 2% at 20 °C, i.e. ¼ of 10 µm or 5 N·m",
            "§ 5 and ¶ 7 of the Act",
            // Ngôn ngữ Latin khác.
            "Mañana el niño comerá piñas en España, ¿verdad? ¡Sí, señor!",
            "Não há solução fácil; a decisão é da organização, irmãos.",
            "Perché la città è più bella? Però non lo so, sarò lì già venerdì.",
            "Får jag låna din båt på lördag? Hälsa Åsa från mig.",
            "Rødgrød med fløde på en ø i åen, tak for mad.",
            "Hyvää päivää, mitä kuuluu? Äiti on töissä.",
            "El col·legi és a prop, són les nou i això és així.",
            // ASCII và chữ khác hệ.
            "",
            "plain ascii",
            "C:\\Users\\name\\file.txt",
            "Привет, мир",
            "漢字とかな",
            "🙂🙂 é 🙂",
            // Một từ chưa đủ bằng chứng.
            "Vieät",
            "ViÖt",
        ]
        .map(str::to_owned),
    );
    for text in texts {
        assert_eq!(detect_legacy_encoding(&text), None, "{text}");
    }
}

#[test]
fn unicode_vietnamese_is_recognised_as_such() {
    assert!(has_unicode_only_vietnamese("Cộng hòa"));
    assert!(has_unicode_only_vietnamese("Co\u{323}\u{302}ng"));
    assert!(!has_unicode_only_vietnamese("Coäng hoøa"));
    assert!(!has_unicode_only_vietnamese("Céng hßa"));
}
