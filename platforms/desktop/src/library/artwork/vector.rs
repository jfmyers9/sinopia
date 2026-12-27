//! Local, static SVG diagrams only. Disable both of usvg's image resolvers
//! even after checking the XML. Never pass SVG to an OS document viewer.
use super::Raster;
use resvg::{tiny_skia, usvg};

impl Raster {
    pub(crate) fn illustration(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&[0xff, 0xd8]) || bytes.starts_with(b"\x89PNG") {
            return Self::decode(bytes);
        }
        if bytes.len() > 256 * 1024 {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let doc = usvg::roxmltree::Document::parse_with_options(
            text,
            usvg::roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 4096,
            },
        )
        .ok()?;
        if doc.root_element().tag_name().name() != "svg" {
            return None;
        }
        // Refuse expanding references, nested documents, CSS rules, filters
        // and arbitrary resource loads. Keep both path input and depth small.
        for node in doc.descendants().filter(|n| n.is_element()) {
            if node.ancestors().take(34).count() > 33
                || !matches!(
                    node.tag_name().name(),
                    "svg"
                        | "g"
                        | "defs"
                        | "linearGradient"
                        | "radialGradient"
                        | "stop"
                        | "title"
                        | "desc"
                        | "path"
                        | "rect"
                        | "circle"
                        | "ellipse"
                        | "line"
                        | "polygon"
                        | "polyline"
                        | "text"
                        | "tspan"
                )
            {
                return None;
            }
            for attr in node.attributes() {
                if attr.name().starts_with("on")
                    || matches!(attr.name(), "href" | "filter" | "stroke-dasharray")
                    || attr.value().len() > 32768
                    || (attr.name() == "style" && attr.value().contains("dasharray"))
                {
                    return None;
                }
            }
        }
        let mut options = usvg::Options {
            font_family: "Liberation Sans".into(),
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: Box::new(|_, _, _| None),
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        if doc.descendants().any(|n| n.has_tag_name("text")) {
            let db = options.fontdb_mut();
            db.load_font_source(usvg::fontdb::Source::Binary(std::sync::Arc::new(
                sinopia_fonts::SANS,
            )));
            db.set_sans_serif_family("Liberation Sans");
        }
        let tree = usvg::Tree::from_xmltree(&doc, &options).ok()?;
        if tree.root().children().is_empty() {
            return None;
        }
        let size = tree.size();
        let side = size.width().max(size.height());
        if !(0.01..=65536.).contains(&side) {
            return None;
        }
        let scale = 1536. / side;
        let w = (size.width() * scale).round().max(1.) as usize;
        let h = (size.height() * scale).round().max(1.) as usize;
        let mut image = Self::new(w, h, 4)?;
        let mut canvas = tiny_skia::PixmapMut::from_bytes(&mut image.bytes, w as u32, h as u32)?;
        canvas.fill(tiny_skia::Color::WHITE);
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut canvas,
        );
        Some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagrams_use_bundled_labels_and_never_load_resources() {
        let image=Raster::illustration(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><path d="M0 0H60V100H0Z" fill="red"/><text x="80" y="60" font-size="30">N</text></svg>"#).unwrap();
        assert_eq!(image.sample(20, 20, 200, 100), [255, 0, 0]);
        assert!((80..120).any(|x| (25..65).any(|y| image.sample(x, y, 200, 100)[0] < 100)));
        for bad in [
            "<image href='file:///tmp/local'/>",
            "<use href='#a'/>",
            "<script/>",
            "<foreignObject/>",
            "<filter/>",
        ] {
            assert!(
                Raster::illustration(
                    format!("<svg xmlns='http://www.w3.org/2000/svg'><circle r='10'/>{bad}</svg>")
                        .as_bytes()
                )
                .is_none()
            );
        }
        assert!(Raster::illustration(&vec![b' '; 256 * 1024 + 1]).is_none());
    }
}
