pub use blockcell_tool_api::evidence::*;
#[cfg(test)]
use serde_json::json;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_errors_explain_how_to_correct_the_call() {
        for (params, expected, example) in [
            (
                json!({"verification":{"kind":"unittest","target":"test_slug.py"}}),
                "verification.kind",
                r#"{"kind":"test","target":"tests/test_slug.py"}"#,
            ),
            (
                json!({"verification":{"kind":"test"}}),
                "verification.target",
                "omit verification and pass command alone",
            ),
            (
                json!({"task_contract":{"output_files":["report.json"]}}),
                "task_contract.deliverables",
                r#"[{"path":"report.json"}]"#,
            ),
            (
                json!({"task_contract":{"deliverables":[{"path":42}]}}),
                "task_contract.deliverables[0].path",
                r#"[{"path":"report.json"}]"#,
            ),
        ] {
            let error = ExecutionAnnotations::parse(&params)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{error}");
            assert!(error.contains(example), "{error}");
        }
    }

    #[test]
    fn legacy_contract_is_parsed_and_prohibitions_are_enforced() {
        let mut params = json!({"task_contract":{"verification":"deferred","deliverables":[{"path":"report.json"}]}});
        let contract = ExecutionAnnotations::parse(&params)
            .unwrap()
            .task_contract
            .unwrap();
        assert!(!contract.verification.permits_execution());
        assert_eq!(contract.deliverables[0].path, "report.json");

        params["verification"] = json!({"kind":"test","target":"tests"});
        assert!(ExecutionAnnotations::parse(&params).is_err());
    }
}

#[cfg(test)]
mod read_only_command_tests {
    use super::is_plain_read_command;

    #[test]
    fn plain_reads_are_recognised() {
        for command in [
            "cat notice.html",
            "head -n 8 sales.csv",
            "tail -n 5 report.md",
            "wc -l sales.csv",
            "ls -la",
            "pwd",
            "stat report.md",
            "file report.md",
        ] {
            assert!(
                is_plain_read_command(command),
                "expected read-only: {command}"
            );
        }
    }

    #[test]
    fn shell_syntax_keeps_the_effect_unknown() {
        for command in [
            "cat a.txt | grep x",
            "cat a.txt > b.txt",
            "cat a.txt; rm b.txt",
            "cat $HOME/secret",
            "cat `whoami`",
            "cat $(ls)",
            "cat a.txt && rm -rf out",
            "cat (x)",
            "echo hi",
            "python3 -c 'print(1)'",
            "node -e 'process.exit(0)'",
            "sed -i 's/a/b/' f.txt",
        ] {
            assert!(
                !is_plain_read_command(command),
                "must stay unknown: {command}"
            );
        }
    }

    #[test]
    fn options_that_can_write_are_not_treated_as_reads() {
        // Long options may map to an extensible variant; BSD `file -C` writes a
        // compiled magic database.
        assert!(!is_plain_read_command("wc --files0-from=list.txt"));
        assert!(!is_plain_read_command("file -C -m magic"));
        assert!(!is_plain_read_command("cat {file}"));
    }

    #[test]
    fn empty_command_is_not_a_read() {
        assert!(!is_plain_read_command(""));
        assert!(!is_plain_read_command("   "));
    }
}
