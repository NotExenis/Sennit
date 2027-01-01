# Grammar for Blood (`.blood`)

From https://github.com/anomalyco/tree-sitter-blood at commit 538683061 (2026-12-22, grammar 0.1.0),
Copyright (c) 2026 Anomaly, MIT (`LICENSE` here). `parser.c`, `scanner.c` and `tree_sitter/` are
unchanged. In `highlights.scm` the rule for raw identifiers (`r#fn`) is moved to the end: our
highlighter takes the first of two rules for the same word, the editors it was written for the last.

To update: copy the same files again (upstream keeps the generated parser) and move that rule.
