//! Ma trận chuẩn hóa và chấm điểm tiếng Việt.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use unicode_normalization::UnicodeNormalization;
use winkit_core::{
    PreparedQuery, accent_key, fold_into, fold_vietnamese, score_vietnamese_match as score,
};

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: mọi lời gọi được chuyển nguyên vẹn cho `System`; bộ đếm là `Cell` khởi tạo hằng trong
// thread-local nên không cấp phát lại từ bên trong allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        // SAFETY: bên gọi bảo đảm điều kiện của `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` do chính `System` cấp phát với cùng `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        // SAFETY: `ptr` do chính `System` cấp phát với cùng `layout`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn nfd(text: &str) -> String {
    text.nfd().collect()
}

#[test]
fn folds_every_vietnamese_vowel_in_all_forms() {
    let table = [
        ("aàáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("eèéẻẽẹêềếểễệ", 'e'),
        ("iìíỉĩị", 'i'),
        ("oòóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("uùúủũụưừứửữự", 'u'),
        ("yỳýỷỹỵ", 'y'),
        ("dđ", 'd'),
    ];
    for (letters, base) in table {
        for letter in letters.chars() {
            for form in [letter.to_string(), letter.to_uppercase().to_string()] {
                let expected = base.to_string();
                assert_eq!(fold_vietnamese(&form), expected, "NFC {form}");
                assert_eq!(fold_vietnamese(&nfd(&form)), expected, "NFD {form}");
            }
        }
    }
}

#[test]
fn folds_all_lookalike_d_letters() {
    for d in ['đ', 'Đ', '\u{00D0}', '\u{00F0}', '\u{0189}', '\u{0256}'] {
        assert_eq!(
            fold_vietnamese(&format!("{d}à Nẵng")),
            "da nang",
            "U+{:04X}",
            d as u32
        );
        let points = score("da nang", &format!("{d}à Nẵng"));
        assert_eq!(points, Some(450), "U+{:04X}", d as u32);
    }
}

#[test]
fn semi_composed_input_equals_composed() {
    // "ệ" có thể là ê + dấu nặng, hoặc ẹ + dấu mũ.
    for form in [
        "ê\u{0323}",
        "ẹ\u{0302}",
        "e\u{0302}\u{0323}",
        "e\u{0323}\u{0302}",
    ] {
        assert_eq!(fold_vietnamese(form), "e", "{form:?}");
        assert_eq!(accent_key(form), "ệ", "{form:?}");
    }
    assert_eq!(
        score("việt", "Tiếng Viê\u{0323}t"),
        score("việt", "Tiếng Việt")
    );
}

#[test]
fn query_and_target_normalization_forms_are_interchangeable() {
    let composed = "Hợp đồng";
    let semi = "Hơ\u{0323}p đô\u{0300}ng";
    let targets = [composed.to_owned(), nfd(composed), semi.to_owned()];
    for target in &targets {
        // Đầu từ (200) + dư 4 ký tự (46).
        assert_eq!(score("dong", target), Some(246), "{target:?}");
        for query in ["đồng", "ĐỒNG"] {
            assert_eq!(score(query, target), Some(646), "{query} / {target:?}");
            assert_eq!(
                score(&nfd(query), target),
                Some(646),
                "{query} / {target:?}"
            );
        }
    }
}

#[test]
fn accent_match_ranks_above_folded_match() {
    let contract = score("đồng", "Hợp đồng").unwrap();
    let river = score("đồng", "Dòng sông").unwrap();
    assert_eq!(contract, 646);
    // "dong" là tiền tố của "dong song": hạng 300, vẫn thấp hơn mọi hạng đúng dấu.
    assert_eq!(river, 345);
    assert!(contract > river);

    // Hạng đúng dấu thấp nhất vẫn cao hơn hạng bỏ dấu cao nhất.
    let worst_accent = score("ồn", &format!("x{}", "đồng ".repeat(30))).unwrap();
    let best_folded = score("ồn", "on").unwrap();
    assert_eq!((worst_accent, best_folded), (501, 450));
}

#[test]
fn tone_position_variants_match_only_without_accents() {
    // "hoà" (dấu trên a) và "hòa" (dấu trên o) là hai chuỗi NFC khác nhau. P0 chấp nhận chỉ khớp
    // ở tầng bỏ dấu.
    assert_ne!(accent_key("hoà"), accent_key("hòa"));
    assert_eq!(score("hoà", "hòa"), Some(450));
    assert_eq!(score("hòa", "hòa"), Some(850));
}

#[test]
fn lookalike_d_only_matches_without_accents() {
    // accent_key chỉ là NFC + chữ thường, không quy Ð (U+00D0) về Đ.
    assert_eq!(score("đà nẵng", "\u{00D0}à Nẵng"), Some(450));
    assert_eq!(score("đà nẵng", "Đà Nẵng"), Some(850));
}

#[test]
fn every_tier_of_the_scale() {
    let cases = [
        // Truy vấn không dấu, đích có dấu: chỉ tầng bỏ dấu.
        ("dong", "Đồng", 450),
        ("dong", "Đồng hồ", 347),
        ("dong", "Hợp đồng", 246),
        ("ong", "Đồng", 149),
        // Truy vấn không dấu khớp nguyên dạng: +50.
        ("dong", "dong", 500),
        ("dong", "dong ho", 397),
        ("dong", "hop dong", 296),
        ("ong", "dong", 199),
        // Truy vấn có dấu khớp đúng dấu.
        ("đồng", "Đồng", 850),
        ("đồng", "Đồng hồ", 747),
        ("đồng", "Hợp đồng", 646),
        ("ồng", "Đồng", 549),
    ];
    for (query, target, expected) in cases {
        assert_eq!(score(query, target), Some(expected), "{query} / {target}");
    }
    assert_eq!(
        score("đồng", "Đống"),
        Some(450),
        "sai dấu rơi về tầng bỏ dấu"
    );
    assert_eq!(score("dongx", "Đồng"), None);
    assert_eq!(score("dong", ""), None);
}

#[test]
fn word_start_accepts_any_non_alphanumeric_separator() {
    for separator in [" ", "_", "-", ".", "(", "/", "“"] {
        let points = score("cao", &format!("báo{separator}cáo")).unwrap();
        assert!((200..300).contains(&points), "{separator:?}: {points}");
    }
    for glued in ["báocáo", "9cáo", "đcáo"] {
        let points = score("cao", glued).unwrap();
        assert!((100..200).contains(&points), "{glued}: {points}");
    }
}

#[test]
fn word_start_is_found_after_an_inner_or_overlapping_match() {
    let points = score("dong", "xđồng đồng").unwrap();
    assert!((200..300).contains(&points), "{points}");
    // "a a" xuất hiện ở byte 1 (giữa từ) và byte 3 (đầu từ), hai lần gối nhau.
    let points = score("a a", "xa a a").unwrap();
    assert!((200..300).contains(&points), "{points}");
}

#[test]
fn compactness_prefers_shorter_targets_and_saturates() {
    assert!(score("bao", "báo cáo") > score("bao", "báo cáo tài chính"));
    let extra = |n: usize| score("bao", &format!("báo{}", "x".repeat(n)));
    assert_eq!(extra(1), Some(349));
    assert_eq!(extra(48), Some(302));
    assert_eq!(extra(49), Some(301));
    assert_eq!(extra(5000), Some(301));
}

#[test]
fn queries_without_content_are_rejected() {
    for raw in ["", " ", " \t\n\u{00A0}", "\u{0301}", " \u{0301}\u{0323} "] {
        assert!(PreparedQuery::new(raw).is_none(), "{raw:?}");
        assert_eq!(score(raw, "Hợp đồng"), None, "{raw:?}");
    }
}

#[test]
fn prepared_query_exposes_trimmed_keys() {
    let query = PreparedQuery::new("  Hợp ĐỒNG ").unwrap();
    assert_eq!(query.accent(), "hợp đồng");
    assert_eq!(query.folded(), "hop dong");
    assert!(query.has_diacritics());

    let plain = PreparedQuery::new("Hop Dong").unwrap();
    assert_eq!((plain.accent(), plain.folded()), ("hop dong", "hop dong"));
    assert!(!plain.has_diacritics());
}

#[test]
fn fold_into_reuses_buffer_without_leaking_previous_content() {
    let mut buffer = String::new();
    fold_into("Một chuỗi khá dài để cấp phát đủ chỗ", &mut buffer);
    let capacity = buffer.capacity();
    fold_into("Đà", &mut buffer);
    assert_eq!(buffer, "da");
    fold_into("ABC", &mut buffer);
    assert_eq!(buffer, "abc");
    assert_eq!(buffer.capacity(), capacity);
    fold_into("", &mut buffer);
    assert_eq!(buffer, "");
}

#[test]
fn other_scripts_and_emoji_survive_folding() {
    // Dấu dakuten U+3099 nằm ngoài khối dấu Latin nên phải được giữ.
    assert_eq!(fold_vietnamese("が"), "か\u{3099}");
    assert_eq!(fold_vietnamese("👩\u{200D}💻 Mã"), "👩\u{200D}💻 ma");
}

#[test]
fn scoring_does_not_allocate() {
    let targets: Vec<(String, String)> = [
        "Hợp đồng",
        "Dòng sông",
        "xđồng đồng",
        "Máy tính",
        "dong",
        "Đồng",
    ]
    .iter()
    .map(|t| (accent_key(t), fold_vietnamese(t)))
    .collect();
    let queries = ["đồng", "dong", "ong"].map(|q| PreparedQuery::new(q).unwrap());

    let before = ALLOCATIONS.get();
    let mut matched = 0;
    for _ in 0..100 {
        for query in &queries {
            for (accent, folded) in &targets {
                matched += usize::from(query.score(accent, folded).is_some());
            }
        }
    }
    let allocations = ALLOCATIONS.get() - before;
    assert_eq!(allocations, 0);
    assert_eq!(matched, 1500, "5/6 mục khớp với cả ba truy vấn");

    let before = ALLOCATIONS.get();
    std::hint::black_box(accent_key("Đồng"));
    assert!(ALLOCATIONS.get() > before, "bộ đếm phải thực sự hoạt động");
}
