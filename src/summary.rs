//! Derives the low-cardinality query descriptors OpenTelemetry asks a database
//! client to report: `db.operation.name`, `db.collection.name`, and the
//! `db.query.summary` that also names the span.
//!
//! This is deliberately a scanner and not a parser. It reads far enough to find
//! the leading verb and the table it acts on, and gives up rather than guessing —
//! an absent attribute is correct, a wrong one is not.

/// The descriptors extracted from a SQL statement. Every field is optional: a
/// statement the scanner does not recognize yields `Summary::default()`, and the
/// caller records nothing.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary<'a> {
    /// `db.operation.name` — always one of [`OPERATIONS`], never caller text, so
    /// the attribute stays low-cardinality even on malformed input.
    pub operation: Option<&'static str>,
    /// `db.collection.name` — the table the operation names, as written
    /// (including any schema qualifier).
    pub target: Option<&'a str>,
}

impl Summary<'_> {
    /// `db.query.summary`, which is also the span name: `{operation} {target}`,
    /// narrowing to `{operation}` when no table was found.
    pub fn text(&self) -> Option<String> {
        match (self.operation, self.target) {
            (Some(operation), Some(target)) => Some(format!("{operation} {target}")),
            (Some(operation), None) => Some(operation.to_owned()),
            _ => None,
        }
    }
}

/// The verbs reported as `db.operation.name`. Matching against a fixed list is
/// what bounds the attribute's cardinality — an unlisted leading word yields no
/// operation rather than becoming one.
const OPERATIONS: &[&str] = &[
    "ALTER",
    "ANALYZE",
    "BEGIN",
    "CALL",
    "COMMIT",
    "COPY",
    "CREATE",
    "DEALLOCATE",
    "DELETE",
    "DROP",
    "EXECUTE",
    "EXPLAIN",
    "GRANT",
    "INSERT",
    "LISTEN",
    "LOCK",
    "MERGE",
    "NOTIFY",
    "PREPARE",
    "REFRESH",
    "REINDEX",
    "RELEASE",
    "REVOKE",
    "ROLLBACK",
    "SAVEPOINT",
    "SELECT",
    "SET",
    "SHOW",
    "TRUNCATE",
    "UPDATE",
    "VACUUM",
    "VALUES",
    "WITH",
];

/// The statement-shaping verbs a `WITH` prefix can precede, and the only ones for
/// which a target is looked up.
const DML: &[&str] = &["DELETE", "INSERT", "MERGE", "SELECT", "UPDATE"];

/// Scans `sql` for its operation and target table.
pub(crate) fn summarize(sql: &str) -> Summary<'_> {
    let mut words = Words::new(sql);

    let Some(first) = words.next() else {
        return Summary::default();
    };
    let Some(mut operation) = canonical(first.text) else {
        return Summary::default();
    };

    // A `WITH` prefix describes how the statement is fed, not what it does. The
    // CTE bodies are parenthesized, so the verb that actually shapes the
    // statement is the next DML keyword back at depth 0.
    if operation == "WITH" {
        let leading_dml = words.by_ref().find(|word| {
            word.depth == 0 && canonical(word.text).is_some_and(|op| DML.contains(&op))
        });
        match leading_dml.and_then(|word| canonical(word.text)) {
            Some(dml) => operation = dml,
            None => return Summary::default(),
        }
    }

    let target = target_of(operation, &mut words);
    Summary {
        operation: Some(operation),
        target,
    }
}

/// Finds the table `operation` acts on, reading from just past the operation
/// keyword. Only depth-0 anchors count, so a `FROM` inside a subquery cannot be
/// mistaken for the outer statement's table.
fn target_of<'a>(operation: &str, words: &mut Words<'a>) -> Option<&'a str> {
    let anchor = match operation {
        "DELETE" | "SELECT" => Some("FROM"),
        "INSERT" | "MERGE" => Some("INTO"),
        // `UPDATE` names its table directly, with no intervening keyword.
        "UPDATE" => None,
        _ => return None,
    };

    if let Some(anchor) = anchor {
        words.find(|word| word.depth == 0 && word.text.eq_ignore_ascii_case(anchor))?;
    }

    // `DELETE FROM ONLY t` / `UPDATE ONLY t` — the modifier sits where the table
    // otherwise would.
    let mut next = words.next()?;
    if next.text.eq_ignore_ascii_case("ONLY") {
        next = words.next()?;
    }
    (next.depth == 0).then_some(next.text)
}

/// Maps a word to its [`OPERATIONS`] entry, case-insensitively.
fn canonical(word: &str) -> Option<&'static str> {
    OPERATIONS
        .iter()
        .copied()
        .find(|candidate| word.eq_ignore_ascii_case(candidate))
}

/// One bare word, with the parenthesis nesting it was found at.
#[derive(Debug)]
struct Word<'a> {
    text: &'a str,
    depth: usize,
}

/// Yields the words of a SQL statement, skipping comments and string literals and
/// tracking parenthesis depth. Punctuation is dropped; `foo.bar` stays one word so
/// a schema-qualified table survives intact.
struct Words<'a> {
    rest: &'a str,
    depth: usize,
}

impl<'a> Words<'a> {
    fn new(sql: &'a str) -> Self {
        Self {
            rest: sql,
            depth: 0,
        }
    }

    fn advance(&mut self, bytes: usize) {
        self.rest = &self.rest[bytes..];
    }

    /// Skips to just past the terminator, or to the end if unterminated.
    fn skip_past(&mut self, terminator: char) {
        match self.rest.find(terminator) {
            Some(at) => self.advance(at + terminator.len_utf8()),
            None => self.rest = "",
        }
    }

    /// PostgreSQL block comments nest, so this counts depth rather than stopping
    /// at the first `*/`.
    fn skip_block_comment(&mut self) {
        let mut depth = 0usize;
        while !self.rest.is_empty() {
            if self.rest.starts_with("/*") {
                depth += 1;
                self.advance(2);
            } else if self.rest.starts_with("*/") {
                depth -= 1;
                self.advance(2);
                if depth == 0 {
                    return;
                }
            } else {
                self.advance(self.rest.chars().next().map_or(0, char::len_utf8));
            }
        }
    }
}

/// Characters that continue a bare identifier. `.` is included so a qualified
/// name arrives as one word, `$` so placeholders do not fragment.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '.'
}

impl<'a> Iterator for Words<'a> {
    type Item = Word<'a>;

    fn next(&mut self) -> Option<Word<'a>> {
        loop {
            self.rest = self.rest.trim_start();
            let c = self.rest.chars().next()?;

            if self.rest.starts_with("--") {
                self.skip_past('\n');
            } else if self.rest.starts_with("/*") {
                self.skip_block_comment();
            } else if c == '\'' {
                self.advance(1);
                self.skip_past('\'');
            } else if c == '"' {
                // A quoted identifier: yielded without its quotes, so a quoted
                // table name still reads as a table name.
                self.advance(1);
                let end = self.rest.find('"').unwrap_or(self.rest.len());
                let text = &self.rest[..end];
                self.skip_past('"');
                return Some(Word {
                    text,
                    depth: self.depth,
                });
            } else if c == '(' {
                self.depth += 1;
                self.advance(1);
            } else if c == ')' {
                self.depth = self.depth.saturating_sub(1);
                self.advance(1);
            } else if is_word_char(c) {
                let end = self
                    .rest
                    .find(|c: char| !is_word_char(c))
                    .unwrap_or(self.rest.len());
                let text = &self.rest[..end];
                self.advance(end);
                return Some(Word {
                    text,
                    depth: self.depth,
                });
            } else {
                self.advance(c.len_utf8());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_reports_operation_and_table() {
        let parsed = summarize("SELECT id, name FROM users WHERE id = $1");

        assert_eq!(parsed.operation, Some("SELECT"));
        assert_eq!(parsed.target, Some("users"));
        assert_eq!(parsed.text().as_deref(), Some("SELECT users"));
    }

    #[test]
    fn operation_matching_is_case_insensitive_and_canonical() {
        let parsed = summarize("select 1");

        assert_eq!(parsed.operation, Some("SELECT"));
        assert_eq!(parsed.text().as_deref(), Some("SELECT"));
    }

    #[test]
    fn schema_qualified_table_stays_intact() {
        assert_eq!(
            summarize("SELECT * FROM public.users").target,
            Some("public.users")
        );
    }

    #[test]
    fn quoted_table_loses_its_quotes() {
        assert_eq!(
            summarize("SELECT * FROM \"user table\"").target,
            Some("user table")
        );
    }

    #[test]
    fn insert_reads_through_the_column_list() {
        let parsed = summarize(
            "INSERT INTO ari_change_sets(config_id, source_time) VALUES ($1, $2) RETURNING id",
        );

        assert_eq!(parsed.operation, Some("INSERT"));
        assert_eq!(parsed.target, Some("ari_change_sets"));
        assert_eq!(parsed.text().as_deref(), Some("INSERT ari_change_sets"));
    }

    #[test]
    fn update_names_its_table_directly() {
        assert_eq!(
            summarize("UPDATE ari_rates SET amount = $1").target,
            Some("ari_rates")
        );
    }

    #[test]
    fn delete_skips_the_only_modifier() {
        assert_eq!(
            summarize("DELETE FROM ONLY ari_rates WHERE id = $1").target,
            Some("ari_rates")
        );
    }

    #[test]
    fn leading_line_comments_are_skipped() {
        let sql = "-- Inserts the change-set header.\n-- Rolled back on a dry run.\nINSERT INTO ari_change_sets(id) VALUES ($1)";

        assert_eq!(
            summarize(sql).text().as_deref(),
            Some("INSERT ari_change_sets")
        );
    }

    #[test]
    fn nested_block_comments_are_skipped() {
        let sql = "/* outer /* inner */ still comment */ SELECT * FROM users";

        assert_eq!(summarize(sql).text().as_deref(), Some("SELECT users"));
    }

    #[test]
    fn string_literals_cannot_supply_the_table() {
        assert_eq!(
            summarize("SELECT 'FROM decoys' AS label FROM users").target,
            Some("users")
        );
    }

    #[test]
    fn subquery_from_is_not_mistaken_for_the_outer_table() {
        let sql = "SELECT (SELECT count(*) FROM decoys) AS n FROM users WHERE id = $1";

        assert_eq!(summarize(sql).target, Some("users"));
    }

    #[test]
    fn cte_reports_the_statement_it_feeds() {
        let sql = "WITH incoming AS (SELECT 1 FROM staging) SELECT * FROM final ORDER BY id";
        let parsed = summarize(sql);

        assert_eq!(parsed.operation, Some("SELECT"));
        assert_eq!(parsed.target, Some("final"));
        assert_eq!(parsed.text().as_deref(), Some("SELECT final"));
    }

    #[test]
    fn data_modifying_cte_reports_the_outer_statement() {
        let sql = "WITH upsert AS (INSERT INTO ari_rates(id) VALUES ($1)) SELECT * FROM final";

        assert_eq!(summarize(sql).text().as_deref(), Some("SELECT final"));
    }

    #[test]
    fn transaction_control_reports_the_verb_alone() {
        let parsed = summarize("BEGIN");

        assert_eq!(parsed.operation, Some("BEGIN"));
        assert_eq!(parsed.target, None);
        assert_eq!(parsed.text().as_deref(), Some("BEGIN"));
    }

    #[test]
    fn unrecognized_leading_word_yields_nothing() {
        let parsed = summarize("FLARGLE the whole table");

        assert_eq!(parsed, Summary::default());
        assert_eq!(parsed.text(), None);
    }

    #[test]
    fn empty_input_yields_nothing() {
        assert_eq!(summarize("   \n  "), Summary::default());
        assert_eq!(summarize(""), Summary::default());
    }

    #[test]
    fn unterminated_literal_does_not_hang() {
        assert_eq!(
            summarize("SELECT * FROM users WHERE name = 'unclosed").target,
            Some("users")
        );
    }

    #[test]
    fn truncated_statement_yields_no_target() {
        assert_eq!(summarize("SELECT * FROM").target, None);
    }
}
