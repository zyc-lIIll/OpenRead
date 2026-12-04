use super::*;
use serde_json::json;

#[test]
fn read_source_page_range_is_positive_and_at_most_five_pages() {
    assert_eq!(
        page_range(&json!({"page_start":3,"page_end":7})).unwrap(),
        (3, 7)
    );
    assert!(page_range(&json!({"page_start":0,"page_end":1})).is_err());
    assert!(page_range(&json!({"page_start":3,"page_end":8})).is_err());
    assert!(page_range(&json!({"page_start":8,"page_end":7})).is_err());
}

#[test]
fn page_ranges_are_sorted_deduplicated_and_compact() {
    assert_eq!(format_page_ranges(&[9, 3, 2, 3, 1, 6, 8]), "1-3、6、8-9");
    assert_eq!(format_page_ranges(&[]), "");
}
