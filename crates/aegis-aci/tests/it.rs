//! All integration tests of this crate, one test binary (#812): one link
//! instead of one per file. Each file below is a module.

mod common;
#[path = "../../../tests/exec_script.rs"]
mod exec_script;

mod limits;
mod mcp_loop;
mod parts_tools;
mod prompt_cache;
mod python_tools;
mod remote;
mod run_tests;
mod rust_tools;
