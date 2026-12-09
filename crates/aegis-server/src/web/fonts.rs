//! The design system's typefaces (#789), served from the binary: the CSP
//! loads nothing from elsewhere, so Google Fonts cannot be linked. Each
//! file name carries the upstream version, so a URL never changes content
//! and is cached for good, like htmx. Both families are under the SIL Open
//! Font License 1.1; the licences sit beside the files in `static/fonts/`.

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{IMMUTABLE, asset};

macro_rules! fonts {
    ($($name:literal),* $(,)?) => {
        /// Every font file, by the name it is served under.
        pub(super) const FONTS: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../../static/fonts/", $name)))),*
        ];
    };
}

fonts![
    "be-vietnam-pro-v12-400-latin.woff2",
    "be-vietnam-pro-v12-400-latin-ext.woff2",
    "be-vietnam-pro-v12-400-vietnamese.woff2",
    "be-vietnam-pro-v12-500-latin.woff2",
    "be-vietnam-pro-v12-500-latin-ext.woff2",
    "be-vietnam-pro-v12-500-vietnamese.woff2",
    "be-vietnam-pro-v12-600-latin.woff2",
    "be-vietnam-pro-v12-600-latin-ext.woff2",
    "be-vietnam-pro-v12-600-vietnamese.woff2",
    "be-vietnam-pro-v12-700-latin.woff2",
    "be-vietnam-pro-v12-700-latin-ext.woff2",
    "be-vietnam-pro-v12-700-vietnamese.woff2",
    "bricolage-grotesque-v10-700-latin.woff2",
    "bricolage-grotesque-v10-700-latin-ext.woff2",
    "bricolage-grotesque-v10-700-vietnamese.woff2",
];

/// `GET /static/fonts/{name}`: a known file, or 404 for any other name.
pub(super) async fn font(Path(name): Path<String>) -> Response {
    match FONTS.iter().find(|(n, _)| *n == name) {
        Some((_, body)) => asset(body, "font/woff2", IMMUTABLE),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A woff2 file starts with the signature `wOF2`.
    #[test]
    fn every_file_is_woff2() {
        for (name, body) in FONTS {
            assert_eq!(&body[..4], b"wOF2", "{name}");
        }
    }

    /// The stylesheet names only files that are served, and serves none it
    /// does not name.
    #[test]
    fn the_stylesheet_and_the_table_agree() {
        let css = std::str::from_utf8(super::super::CSS).unwrap();
        let named: Vec<&str> = css
            .split("url(\"/static/fonts/")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        let mut served: Vec<&str> = FONTS.iter().map(|(n, _)| *n).collect();
        let mut named_sorted = named.clone();
        named_sorted.sort_unstable();
        served.sort_unstable();
        assert_eq!(named_sorted, served);
    }
}
