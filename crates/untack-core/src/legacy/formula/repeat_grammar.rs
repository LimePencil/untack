//! Finite eligibility policy for repeated and native-import text.
//! These predicates do not parse, render, allocate or change formula errors.
//! Ordinary decoding without import labels retains its existing acceptance.

use super::{Expr, Node};

// Finite native descriptor/name proof; reader table additions must not expand it.
// Only canonical text is proved.
const REPEATED_TEXT_FUNCTIONS: &[u16] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 29, 30, 31, 32, 33, 36, 37, 38, 39, 46, 48, 56, 57, 58, 59, 60, 61, 62, 64, 65, 66, 67, 68,
    69, 70, 71, 72, 73, 74, 76, 77, 78, 82, 86, 97, 98, 99, 100, 101, 102, 105, 109, 111, 112, 113,
    114, 115, 116, 117, 118, 119, 120, 121, 124, 126, 127, 128, 129, 130, 131, 140, 141, 142, 143,
    144, 148, 162, 167, 168, 169, 183, 184, 190, 193, 194, 197, 198, 204, 205, 206, 207, 208, 209,
    210, 211, 212, 213, 214, 215, 219, 220, 221, 222, 228, 229, 230, 231, 232, 233, 234, 247, 261,
    279, 285, 288, 298, 321, 336, 337, 342, 343, 344, 345, 346, 347, 350, 360, 361, 362, 363, 364,
    365, 366, 367,
];

pub(super) fn token_allowed(kind: u8) -> bool {
    matches!(
        kind,
        0x03..=0x19 | 0x1c..=0x2f | 0x39..=0x3d
    )
}

pub(super) fn attribute_allowed(attr: u8) -> bool {
    matches!(
        attr,
        0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20 | 0x21 | 0x40 | 0x41
    )
}

pub(super) fn function_allowed(index: u16) -> bool {
    REPEATED_TEXT_FUNCTIONS.binary_search(&index).is_ok()
}

pub(super) fn function_arity_allowed(index: u16, count: usize) -> bool {
    match index {
        1 => count >= 2,
        169 | 183 | 321 => count >= 1,
        _ => true,
    }
}

pub(super) fn reference_operand(
    kind: u8,
    nodes: &[Node],
    left: usize,
    right: usize,
    precedence: u8,
) -> bool {
    matches!(kind, 0x0f..=0x11)
        && nodes[left].repeat_reference_operand
        && nodes[right].repeat_reference_operand
        && nodes[left].precedence >= precedence
        && nodes[right].precedence > precedence
}

pub(super) fn function_argument_allowed(node: &Node) -> bool {
    !matches!(node.kind, Expr::Binary(",", _, _))
}
