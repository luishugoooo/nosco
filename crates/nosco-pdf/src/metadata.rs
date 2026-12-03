use std::collections::BTreeMap;

use quick_xml::{
    NsReader, XmlVersion,
    events::Event,
    name::{LocalName, ResolveResult},
};

const FIELDS: &[&str] = &[
    "prism:doi",
    "prism:pmid",
    "prism:pmcid",
    "pdfx:PMID",
    "pdfx:PMCID",
    "pdfx:arXiv",
    "pdfx:doi",
    "crossmark:DOI",
    "dc:identifier",
    "prism:publicationName",
    "prism:volume",
    "prism:number",
    "prism:startingPage",
    "prism:endingPage",
    "prism:isbn",
    "prism:issn",
    "prism:eIssn",
    "dc:title",
    "dc:creator",
    "dc:publisher",
    "dc:date",
    "dc:language",
    "xmp:CreateDate",
    "prism:coverDate",
    "prism:publicationDate",
];

type Fields = BTreeMap<String, Vec<String>>;

pub(crate) fn parse_xmp(xml: &[u8]) -> (Fields, Vec<String>) {
    const XML: XmlVersion = XmlVersion::Implicit1_0;
    let mut reader = NsReader::from_reader(xml);
    let mut fields = Fields::new();
    let mut diagnostics = Vec::new();
    let mut stack: Vec<Option<(&str, String)>> = Vec::new();
    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(error) => {
                diagnostics.push(format!(
                    "XMP XML at byte {}: {error}",
                    reader.error_position()
                ));
                break;
            }
        };
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                let (ns, local) = reader.resolver().resolve_element(element.name());
                let key = field(&ns, local).or_else(|| {
                    (namespace(&ns) == Some("rdf") && local.as_ref() == "li")
                        .then(|| stack.iter().rev().flatten().next().map(|(key, _)| *key))
                        .flatten()
                });
                if let ResolveResult::Unknown(prefix) = ns {
                    diagnostics.push(format!("XMP undeclared prefix: {}", prefix));
                }
                for attribute in element.attributes() {
                    let result = (|| -> Result<(), quick_xml::Error> {
                        let attribute = attribute?;
                        let (ns, local) = reader.resolver().resolve_attribute(attribute.key);
                        if let ResolveResult::Unknown(prefix) = &ns {
                            diagnostics
                                .push(format!("XMP undeclared attribute prefix: {}", prefix));
                        }
                        if let Some(key) = field(&ns, local) {
                            save(&mut fields, key, &attribute.normalized_value(XML)?);
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        diagnostics.push(format!("XMP attribute: {error}"));
                    }
                }
                if matches!(event, Event::Start(_)) {
                    stack.push(key.map(|key| (key, String::new())));
                }
            }
            Event::End(_) => {
                if let Some(Some((key, text))) = stack.pop() {
                    save(&mut fields, key, &text);
                }
            }
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                if let Some((_, text)) = stack.iter_mut().rev().flatten().next() {
                    match event {
                        Event::Text(value) => text.push_str(&value.xml_content(XML)),
                        Event::CData(value) => text.push_str(&value.xml_content(XML)),
                        Event::GeneralRef(value) => match value.resolve_char_ref() {
                            Ok(Some(ch)) => text.push(ch),
                            _ => {
                                match quick_xml::escape::resolve_xml_entity(&value.xml_content(XML))
                                {
                                    Some(value) => text.push_str(value),
                                    None => diagnostics.push(format!(
                                        "XMP invalid entity: {}",
                                        value.xml_content(XML)
                                    )),
                                }
                            }
                        },
                        _ => unreachable!(),
                    }
                }
            }
            Event::Eof => {
                if !stack.is_empty() {
                    diagnostics.push("XMP XML ended with unclosed elements".to_owned());
                }
                break;
            }
            _ => {}
        }
    }
    diagnostics.dedup();
    (fields, diagnostics)
}

fn save(fields: &mut Fields, key: &str, value: &str) {
    let value = value.trim();
    if !value.is_empty() {
        fields
            .entry(key.to_owned())
            .or_default()
            .push(value.to_owned());
    }
}

fn namespace(ns: &ResolveResult<'_>) -> Option<&'static str> {
    let ResolveResult::Bound(ns) = ns else {
        return None;
    };
    match ns.as_ref() {
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#" => Some("rdf"),
        "http://purl.org/dc/elements/1.1/" => Some("dc"),
        "http://ns.adobe.com/xap/1.0/" => Some("xmp"),
        "http://ns.adobe.com/pdfx/1.3/" => Some("pdfx"),
        "http://crossref.org/crossmark/1.0/" | "http://crossref.org/crossmark/1.0" => {
            Some("crossmark")
        }
        uri if uri.starts_with("http://prismstandard.org/namespaces/basic/") => Some("prism"),
        _ => None,
    }
}

fn field(ns: &ResolveResult<'_>, local: LocalName<'_>) -> Option<&'static str> {
    let prefix = namespace(ns)?;
    FIELDS.iter().copied().find(|key| {
        key.split_once(':')
            .is_some_and(|(ns, name)| ns == prefix && name == local.as_ref())
    })
}

#[test]
fn reads_xmp_by_namespace_and_reports_truncation() {
    let (fields, diagnostics) = parse_xmp(br#"<r:Description xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:p="http://prismstandard.org/namespaces/basic/2.0/" xmlns:d="http://purl.org/dc/elements/1.1/" p:doi="10.1000/a1"><d:title><r:Alt><r:li>A &amp; B</r:li></r:Alt></d:title><d:creator><r:Seq><r:li>First Author</r:li><r:li>Second Author</r:li></r:Seq></d:creator><p:number>7</p:number><d:title>incomplete"#);
    assert_eq!(fields["prism:doi"], ["10.1000/a1"]);
    assert_eq!(fields["dc:title"], ["A & B"]);
    assert_eq!(fields["dc:creator"], ["First Author", "Second Author"]);
    assert_eq!(fields["prism:number"], ["7"]);
    assert!(!diagnostics.is_empty());
}
