use palindrome::is_palindrome;

#[test]
fn simple_words() {
    assert!(is_palindrome("level"));
    assert!(!is_palindrome("levels"));
}

#[test]
fn ignores_case_spaces_and_punctuation() {
    assert!(is_palindrome("A man, a plan, a canal: Panama"));
    assert!(is_palindrome("No 'x' in Nixon"));
    assert!(!is_palindrome("Hello, world"));
}

#[test]
fn empty_and_digits() {
    assert!(is_palindrome(""));
    assert!(is_palindrome("12321"));
    assert!(!is_palindrome("123"));
}
