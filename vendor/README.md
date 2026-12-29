# Vendored crates

`stylo` is version 0.26.0 from crates.io (<https://github.com/servo/stylo>, MPL-2.0) with changes that aren't upstream:

- `@container` rules and the `cq*` units are parsed if the preference `layout.css.container-queries.enabled` is set. Upstream only does so in Firefox. See `container_queries_enabled` in `prefs.rs`.
- The `resize` property exists. Upstream, it only does so in Firefox.
- `@counter-style` rules are parsed. Upstream only does so in Firefox.
- `shape-outside`, `shape-margin`, `shape-image-threshold` and all `offset` properties exist. Upstream, only `offset-path` does outside of Firefox. `shape-outside` can be a `path()` or `shape()`.
- `column-rule`, `column-fill`, `break-before`, `break-after`, `break-inside`, `orphans` and `widows` exist, also with `-webkit-` where websites use that. Upstream, they only do so in Firefox or not at all.

`html5ever` is version 0.40.1 from crates.io (<https://github.com/servo/html5ever>, MIT OR Apache-2.0) without its tests, examples and benchmarks, and with one change that isn't upstream:

- `<?target data?>` is a processing instruction, as in the current HTML standard, and not a comment. See `split_processing_instruction` in `tokenizer/mod.rs`.
