//! The limits of lowering.md §8. Beyond any of these a query is `too-large`.

pub(crate) const TEXT: usize = 16 * 1024;
pub(crate) const KEYS: usize = 40;
pub(crate) const COLUMNS: usize = 100;
pub(crate) const ORDER_KEYS: usize = 16;
pub(crate) const ROLLUPS: usize = 8;
pub(crate) const LETS: usize = 32;
pub(crate) const NESTING: usize = 64;
pub(crate) const OPERANDS: usize = 200;
pub(crate) const SQL: usize = 256 * 1024;
/// Depth of the parsed tree, a flat chain counting each operand. Nested long chains
/// reach it while keeping each of the limits above; it bounds the recursion of every
/// later pass and stays under SQLite's own depth of 1,000.
pub(crate) const DEPTH: usize = 400;
