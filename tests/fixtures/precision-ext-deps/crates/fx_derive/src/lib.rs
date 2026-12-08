//! Minimal proc-macro crate (no external deps): the derive itself is never
//! expanded by the analyzer (UNSUPPORTED); the dependency edge to it is
//! recorded like any other edge (SUPPORTED).
extern crate proc_macro;

use proc_macro::TokenStream;

#[proc_macro]
pub fn dummy(_input: TokenStream) -> TokenStream {
    TokenStream::new()
}
