/// A synthetic PDF; `n` makes the files differ.
pub(crate) fn pdf(n: u32) -> Vec<u8> {
    format!("%PDF-1.4\n% made-up test document {n}\n%%EOF\n").into_bytes()
}
