use ::ui::hidden_text;

pub(super) fn text_valid(text: &str, maximum: usize) -> bool {
    !text.trim().is_empty() && text.len() <= maximum && !text.contains('\0')
}

pub(super) fn memory_text_valid(text: &str, maximum: usize) -> bool {
    text_valid(text, maximum) && !hidden_text(text)
}
