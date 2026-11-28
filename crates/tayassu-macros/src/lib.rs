//! Procedural derive macros for `tayassu` validated domain newtypes.

use proc_macro::{TokenStream, TokenTree};

/// Derives `as_str`, `FromStr`, `TryFrom<String>`, `From<Self> for String`, `AsRef<str>`,
/// and `Display` for a single-field tuple struct `struct Name(String)` implementing `SlugSpec`.
///
/// # Panics
///
/// Panics at compile time if applied to an item other than a named struct.
#[proc_macro_derive(SlugNewtype)]
pub fn derive_slug_newtype(input: TokenStream) -> TokenStream {
    let name = extract_type_name(input);
    let expanded = format!(
        r"
        impl {name} {{
            /// Returns the normalized underlying string slice.
            #[must_use]
            pub fn as_str(&self) -> &str {{
                &self.0
            }}
        }}

        impl ::std::str::FromStr for {name} {{
            type Err = crate::error::CoreError;

            fn from_str(raw: &str) -> Result<Self, Self::Err> {{
                <Self as crate::account::SlugSpec>::validate_and_normalize(raw).map(Self)
            }}
        }}

        impl TryFrom<String> for {name} {{
            type Error = crate::error::CoreError;

            fn try_from(value: String) -> Result<Self, Self::Error> {{
                value.parse()
            }}
        }}

        impl From<{name}> for String {{
            fn from(slug: {name}) -> Self {{
                slug.0
            }}
        }}

        impl AsRef<str> for {name} {{
            fn as_ref(&self) -> &str {{
                self.as_str()
            }}
        }}

        impl ::std::fmt::Display for {name} {{
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {{
                f.pad(&self.0)
            }}
        }}
        "
    );
    expanded
        .parse()
        .expect("generated SlugNewtype impls must be valid Rust tokens")
}

fn extract_type_name(input: TokenStream) -> String {
    let mut iter = input.into_iter();
    while let Some(token) = iter.next() {
        if let TokenTree::Ident(ident) = token
            && ident.to_string() == "struct"
        {
            for next in iter.by_ref() {
                if let TokenTree::Ident(type_ident) = next {
                    return type_ident.to_string();
                }
            }
        }
    }
    panic!("SlugNewtype can only be derived on named structs")
}
