//! Keep type definitions and constructors in workload requests.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use syn::spanned::Spanned;
use syn::visit::Visit;

struct Names(BTreeSet<String>);

impl<'ast> Visit<'ast> for Names {
    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        self.0.insert(ident.to_string());
    }
}

fn names(source: &str) -> BTreeSet<String> {
    let mut names = Names(BTreeSet::new());
    if let Ok(file) = syn::parse_file(source) {
        names.visit_file(&file);
    }
    names.0
}

fn text(source: &str, span: proc_macro2::Span) -> String {
    source[span.byte_range()].to_owned()
}

fn items(source: &syn::File) -> Vec<&syn::Item> {
    fn collect<'a>(items: &'a [syn::Item], out: &mut Vec<&'a syn::Item>) {
        for item in items {
            out.push(item);
            if let syn::Item::Mod(module) = item {
                if let Some((_, nested)) = &module.content {
                    collect(nested, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    collect(&source.items, &mut out);
    out
}

pub(super) fn local(source: &str, function: &str) -> String {
    let Ok(file) = syn::parse_file(source) else {
        return String::new();
    };
    let mut out = String::new();
    let mut modules = Vec::new();
    for item in items(&file) {
        match item {
            syn::Item::Use(item) => {
                out.push_str(&text(source, item.span()));
                out.push('\n');
            }
            syn::Item::Mod(module) => modules.push(module.ident.to_string()),
            syn::Item::Impl(item) if item.items.iter().any(|method| matches!(method,
                    syn::ImplItem::Fn(method) if function.ends_with(&format!("::{}", method.sig.ident)))) => {
                out.push_str(&format!("Enclosing type: {}\n", text(source, item.self_ty.span())));
            }
            _ => {}
        }
    }
    out.push_str(&format!("Existing module names: {}\n", modules.join(", ")));
    let spans = crate::selector::function_spans(source);
    if let Some(example) = spans
        .iter()
        .find(|span| span.is_test && span.source.len() <= 2500)
    {
        out.push_str(&format!(
            "\nExisting test or fixture {}:\n```rust\n{}\n```\n",
            example.path, example.source
        ));
    }
    out
}

pub(super) async fn repository(root: &Path, function: &str, source: &str) -> Result<String> {
    let selected = crate::selector::function_spans(source)
        .into_iter()
        .find(|span| span.path == function);
    let Some(selected) = selected else {
        return Ok(String::new());
    };
    let mut needed = names(&selected.source);
    // Method receivers do not name their type in the function body.
    needed.extend(
        function
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
    );
    let spans = crate::analysis::collect_spans(root).await?;
    let mut sources = Vec::new();
    let mut paths: Vec<_> = spans.keys().collect();
    paths.sort();
    for path in paths {
        let source = std::fs::read_to_string(root.join(path))?;
        if let Ok(syntax) = syn::parse_file(&source) {
            sources.push((path, source, syntax));
        }
    }
    // Follow aliases so an AstNode input also supplies Node and Ast.
    loop {
        let before = needed.len();
        for (_, source, syntax) in &sources {
            for item in items(syntax) {
                if let syn::Item::Type(alias) = item {
                    if needed.contains(&alias.ident.to_string()) {
                        needed.extend(names(&text(source, alias.span())));
                    }
                }
            }
        }
        if before == needed.len() {
            break;
        }
    }
    let mut out = String::new();
    for (path, source, syntax) in &sources {
        for item in items(syntax) {
            let name = match item {
                syn::Item::Struct(item) => Some(&item.ident),
                syn::Item::Enum(item) => Some(&item.ident),
                syn::Item::Type(item) => Some(&item.ident),
                _ => None,
            };
            if name.is_some_and(|name| needed.contains(&name.to_string())) {
                out.push_str(&format!(
                    "\nType source {path}:\n```rust\n{}\n```\n",
                    text(source, item.span())
                ));
            }
            if let syn::Item::Impl(implementation) = item {
                let syn::Type::Path(owner) = &*implementation.self_ty else {
                    continue;
                };
                if !owner
                    .path
                    .segments
                    .last()
                    .is_some_and(|segment| needed.contains(&segment.ident.to_string()))
                {
                    continue;
                }
                for method in &implementation.items {
                    if let syn::ImplItem::Fn(method) = method {
                        if matches!(method.sig.ident.to_string().as_str(), "new" | "default") {
                            out.push_str(&format!(
                                "\nConstructor source {path}, type {}:\n```rust\n{}\n```\n",
                                text(source, implementation.self_ty.span()),
                                text(source, method.span())
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn required_context_follows_aliases_and_keeps_constructor_bodies() {
        let root = tempfile::tempdir().unwrap();
        let init = crate::process::run(
            root.path(),
            "git",
            &["init", "-q"],
            &[],
            std::time::Duration::from_secs(10),
        )
        .await;
        assert!(init.success);
        let source = "use crate::model::Input;\nfn work(input: &Input) -> usize { input.len }\n";
        std::fs::write(root.path().join("lib.rs"), source).unwrap();
        std::fs::write(root.path().join("model.rs"), "pub type Input = Record;\npub struct Record { pub len: usize }\nimpl Record { pub fn new() -> Self { Self { len: 0 } } }\npub struct Unrelated;\n").unwrap();
        let context = repository(root.path(), "work", source).await.unwrap();
        assert!(context.contains("pub type Input = Record;"));
        assert!(context.contains("pub struct Record { pub len: usize }"));
        assert!(context.contains("pub fn new() -> Self { Self { len: 0 } }"));
        assert!(!context.contains("Unrelated"));
    }
}
