//! placeholder
pub mod generated;
/// One operation.
#[derive(Debug, Clone, Copy)]
pub struct Operation { pub id: &'static str, pub method: &'static str, pub path: &'static str, pub auth: &'static str, pub summary: &'static str, pub available: bool, pub flags: &'static [&'static str] }
