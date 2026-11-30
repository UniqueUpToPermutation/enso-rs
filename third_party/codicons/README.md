# Codicons

VS Code's icon font, from [`@vscode/codicons`](https://github.com/microsoft/vscode-codicons)
version 0.0.46-24 (npm's `latest`), `dist/codicon.ttf`, unmodified.

Licence: the icons are © Microsoft Corporation, licensed under Creative
Commons Attribution 4.0 International ([LICENSE](LICENSE)).

Used by `enso-ui` (`icons.rs`), so the compute-graph view, which runs in the
VS Code extension, shows the same icons as VS Code itself. To update: `npm
pack @vscode/codicons`, copy `dist/codicon.ttf` here, and check that the
codepoints in `icons.rs` still match `dist/codicon.csv`.
