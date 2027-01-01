//! Turn-scoped completion evidence. No natural-language requirements are inferred here.
use blockcell_core::task_contract::{TaskContract, VerificationPolicy};
use blockcell_tool_api::evidence::{
    CommandOperation, ExecutionAnnotations, VerificationIntent, VerificationKind, WorkspaceEffect,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct TurnGuidance {
    notified_failures: HashSet<String>,
    coding_stage: u8,
}

impl TurnGuidance {
    pub(super) fn coding_checkpoint(
        &mut self,
        guard: &super::ToolLoopGuard,
        has_progress: bool,
        can_delegate: bool,
    ) -> Option<String> {
        let remaining = guard.global_limit.saturating_sub(guard.total_calls);
        if guard.global_limit < 32 || remaining == 0 || self.coding_stage == 3 {
            return None;
        }
        let inspections: u32 = [
            "read_file", "grep", "glob", "list_dir", "find_references", "code_intelligence",
        ]
        .iter()
        .filter_map(|name| guard.call_counts().get(*name))
        .sum();
        let (stage, action) = if remaining <= guard.global_limit / 4 {
            (3, "Check requested behavior against existing tests or callers. Trace the simplest valid input to its observable result before special cases. Verify where valid inputs skipped by a guard are handled. For stateful changes, check empty results and sequences within and across boundaries. Fix gaps within scope and report unverified behavior.")
        } else if has_progress {
            return None;
        } else if inspections >= (guard.global_limit / 2).min(56) {
            (2, "Avoid repeating the survey. If changes were requested, implement the first coherent part or look up only the specific fact blocking it.")
        } else if inspections >= (guard.global_limit / 5).min(24) {
            (1, if can_delegate {
                "If changes were requested, start a focused edit once the contract is clear. Consider spawn_agent only for an independent part that can proceed alongside your work."
            } else {
                "For requested changes, start a focused edit as soon as the relevant contract is clear. Use targeted lookups rather than a broader survey."
            })
        } else {
            return None;
        };
        if self.coding_stage >= stage {
            return None;
        }
        self.coding_stage = stage;
        Some(format!("Runtime checkpoint: {remaining} tool calls remaining (ceiling, not a goal). {action} Keep analysis-only tasks read-only and respect verification constraints."))
    }

    pub fn new_failures(&mut self, failures: &HashMap<String, u32>) -> Vec<String> {
        self.notified_failures
            .retain(|name| failures.get(name).is_some_and(|count| *count >= 2));
        let mut fresh: Vec<_> = failures
            .iter()
            .filter(|(name, count)| **count >= 2 && self.notified_failures.insert((*name).clone()))
            .map(|(name, count)| format!("{name} ({count}x)"))
            .collect();
        fresh.sort();
        fresh
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct CheckContext {
    executor: String,
    session: Option<String>,
    working_dir: Option<String>,
    sandbox_policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct CheckIdentity {
    command: String,
    context: Option<CheckContext>,
}

#[derive(Default)]
struct FailedCheck {
    failed_before_edit: bool,
    attempts: usize,
    revision: usize,
    workspace_revision: usize,
    regression_revision: Option<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolEvidence {
    pub operation: CommandOperation,
    pub annotations: ExecutionAnnotations,
    pub effect: WorkspaceEffect,
    pub command: Option<String>,
    check_context: Option<CheckContext>,
    pub process: Option<String>,
    pub running: bool,
    pub completed: bool,
    pub failed: bool,
    check_exit_failed: bool,
    pub rejection: Option<&'static str>,
    pub check_candidate: bool,
    pub diagnostics: Vec<Value>,
}

impl Default for ToolEvidence {
    fn default() -> Self {
        Self {
            operation: CommandOperation::None,
            annotations: ExecutionAnnotations::default(),
            effect: WorkspaceEffect::None,
            command: None,
            check_context: None,
            process: None,
            running: false,
            completed: false,
            failed: false,
            check_exit_failed: false,
            rejection: None,
            check_candidate: false,
            diagnostics: Vec::new(),
        }
    }
}

impl ToolEvidence {
    #[cfg(test)]
    pub fn from_execution_with_policy(
        tool: &dyn blockcell_tool_api::Tool,
        args: &Value,
        result: &Value,
        policy: &blockcell_core::config::VerificationConfig,
    ) -> Self {
        Self::from_execution_with_runtime(
            &blockcell_tools::runtime_adapter::LocalToolRuntime,
            tool,
            args,
            result,
            policy,
        )
    }

    #[cfg(test)]
    pub fn from_execution(
        tool: &dyn blockcell_tool_api::Tool,
        args: &Value,
        result: &Value,
    ) -> Self {
        Self::from_execution_with_policy(tool, args, result, &Default::default())
    }

    pub fn from_execution_with_runtime(
        tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
        tool: &dyn blockcell_tool_api::Tool,
        args: &Value,
        result: &Value,
        policy: &blockcell_core::config::VerificationConfig,
    ) -> Self {
        let intent =
            tool_runtime.command_intent_with_policy(args, policy, result["pipefail"] == true);
        let process = ["job_id", "session_id"].into_iter().find_map(|field| {
            result
                .get(field)
                .and_then(Value::as_str)
                .or_else(|| args.get(field).and_then(Value::as_str))
                .map(|id| format!("{field}:{id}"))
        });
        let mut annotations = if tool.accepts_execution_annotations() {
            ExecutionAnnotations::parse(args).unwrap_or_default()
        } else {
            ExecutionAnnotations::default()
        };
        let operation = tool.command_operation(args);
        let check_candidate = args.get("verification").is_some() || intent.is_some();
        let rejection = (intent.is_none()
            && operation == CommandOperation::Launch
            && tool.supports_verification())
        .then(|| tool_runtime.command_rejection_reason(args))
        .flatten();
        // Keep task requirements, but never turn an unchecked declaration into
        // successful verification evidence. Poll/input arguments are not launches.
        annotations.verification =
            if operation == CommandOperation::Launch && tool.supports_verification() {
                intent
            } else {
                None
            };
        Self {
            operation,
            annotations,
            effect: if matches!(tool.schema().name.as_str(), "write_file" | "edit_file")
                && docs_only_paths(args, policy)
            {
                WorkspaceEffect::None
            } else {
                tool.workspace_effect(args)
            },
            command: (operation == CommandOperation::Launch)
                .then(|| {
                    args.get("command")
                        .or_else(|| args.get("cmd"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .flatten(),
            check_context: (operation == CommandOperation::Launch).then(|| {
                let session = result["session_id"]
                    .as_str()
                    .or_else(|| args["session_id"].as_str())
                    .map(str::to_owned);
                let working_dir = result["working_dir"]
                    .as_str()
                    .or_else(|| args["working_dir"].as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        let path = tool_runtime.session_cwd(session.as_deref()?)??;
                        Some(path.to_string_lossy().into_owned())
                    });
                CheckContext {
                    executor: tool.schema().name,
                    session,
                    working_dir,
                    sandbox_policy: result["sandbox_policy"]
                        .as_str()
                        .or_else(|| args["sandbox_policy"].as_str())
                        .map(str::to_owned),
                }
            }),
            process,
            running: result["running"] == true || result["status"] == "running",
            completed: blockcell_tool_api::evidence::completed_successfully(result),
            // A tool can successfully return a failed process result as JSON.
            // Transport-level success must not hide a failed verification.
            failed: result["exit_code"].as_i64().is_some_and(|code| code != 0)
                || result["timed_out"] == true,
            check_exit_failed: matches!(result["exit_code"].as_i64(), Some(1..=123))
                && result["timed_out"] != true,
            rejection,
            check_candidate,
            diagnostics: Vec::new(),
        }
    }
}

fn docs_only_paths(args: &Value, policy: &blockcell_core::config::VerificationConfig) -> bool {
    let paths: Vec<_> = if let Some(files) = args.get("files").and_then(Value::as_array) {
        files
            .iter()
            .map(|file| file.get("path").and_then(Value::as_str))
            .collect()
    } else {
        vec![args.get("path").and_then(Value::as_str)]
    };
    !paths.is_empty()
        && paths.iter().all(|path| {
            path.is_some_and(|path| {
                std::path::Path::new(path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        policy
                            .ignore_extensions
                            .iter()
                            .any(|ignored| ignored.eq_ignore_ascii_case(ext))
                    })
            })
        })
}

pub(crate) struct TaskProgress {
    file_observation: Option<blockcell_tool_api::file_observation::ToolFileObservationHandle>,
    pub verification_policy: blockcell_core::config::VerificationConfig,
    pub contract: TaskContract,
    revision: usize,
    workspace_revision: usize,
    delivery_revision: usize,
    failed_checks: HashMap<CheckIdentity, FailedCheck>,
    baseline_passes: HashSet<CheckIdentity>,
    notified_failed_checks: HashSet<CheckIdentity>,
    failure_feedback: Option<String>,
    repair_candidate: Option<(CheckIdentity, Vec<Value>)>,
    repair_hints: u8,
    recheck: Option<CheckIdentity>,
    changed: bool,
    uncertain_effects: bool,
    verified_revision: Option<usize>,
    pending: HashMap<String, (VerificationIntent, CheckIdentity, usize, usize)>,
    pub last_verification: Option<(VerificationIntent, String)>,
    last_rejection: Option<(&'static str, bool)>,
    test_required: bool,
    successful_check: Option<(CheckIdentity, usize)>,
    pub duplicate_check: bool,
    initial_outputs: HashMap<String, Option<super::FileVersion>>,
    /// 本轮开始时间。`must_update` 的语义是「本轮更新」，所以基线必须是轮次起点，
    /// 而不是契约注册的时刻——模型常常先写文件、再声明契约，用注册时刻做基线会让
    /// 已经写好的产物永远判为「未更新」，逼它重写一遍同内容。
    turn_started_at: std::time::SystemTime,
}

impl Default for TaskProgress {
    fn default() -> Self {
        Self {
            file_observation: {
                #[cfg(test)]
                {
                    Some(std::sync::Arc::new(
                        blockcell_tools::file_observation::LocalToolFileObservation,
                    ))
                }
                #[cfg(not(test))]
                {
                    None
                }
            },
            verification_policy: Default::default(),
            contract: TaskContract::default(),
            revision: 0,
            workspace_revision: 0,
            delivery_revision: 0,
            failed_checks: HashMap::new(),
            baseline_passes: HashSet::new(),
            notified_failed_checks: HashSet::new(),
            failure_feedback: None,
            repair_candidate: None,
            repair_hints: 0,
            recheck: None,
            changed: false,
            uncertain_effects: false,
            verified_revision: None,
            pending: HashMap::new(),
            last_verification: None,
            last_rejection: None,
            test_required: false,
            successful_check: None,
            duplicate_check: false,
            initial_outputs: HashMap::new(),
            turn_started_at: std::time::SystemTime::now(),
        }
    }
}

impl TaskProgress {
    pub fn with_file_observation(
        mut self,
        observer: blockcell_tool_api::file_observation::ToolFileObservationHandle,
    ) -> Self {
        self.file_observation = Some(observer);
        self
    }

    fn observed_file_version(
        &self,
        path: &std::path::Path,
    ) -> std::io::Result<Option<super::FileVersion>> {
        let observer = self.file_observation.as_ref().ok_or_else(|| {
            std::io::Error::other("Tool file observation backend is not configured")
        })?;
        super::tool_pipeline::file_version(observer.as_ref(), path)
    }

    pub fn register_contract_value(
        &mut self,
        value: &Value,
        workspace: &std::path::Path,
    ) -> blockcell_core::Result<()> {
        let contract: TaskContract = serde_json::from_value(value.clone())?;
        contract.validate()?;
        self.register_contract(&contract, workspace);
        Ok(())
    }

    pub fn register_contract(&mut self, contract: &TaskContract, workspace: &std::path::Path) {
        // An omitted/default field must not silently erase requirements
        // already recorded earlier in this turn.
        self.contract.verification = match (self.contract.verification, contract.verification) {
            (VerificationPolicy::Forbidden, _) | (_, VerificationPolicy::Forbidden) => {
                VerificationPolicy::Forbidden
            }
            (VerificationPolicy::Deferred, _) | (_, VerificationPolicy::Deferred) => {
                VerificationPolicy::Deferred
            }
            (VerificationPolicy::Required, _) | (_, VerificationPolicy::Required) => {
                VerificationPolicy::Required
            }
            _ => VerificationPolicy::Allowed,
        };
        for item in &contract.deliverables {
            if let Some(existing) = self
                .contract
                .deliverables
                .iter_mut()
                .find(|existing| existing.path == item.path)
            {
                existing.required |= item.required;
                existing.must_update |= item.must_update;
            } else if self.contract.deliverables.len() < 32 {
                self.contract.deliverables.push(item.clone());
            }
        }

        for item in &self.contract.deliverables {
            if item.must_update && !self.initial_outputs.contains_key(&item.path) {
                if let Some(path) =
                    blockcell_core::task_contract::resolve_workspace_output(workspace, &item.path)
                {
                    if let Ok(version) = self.observed_file_version(&path) {
                        self.initial_outputs.insert(item.path.clone(), version);
                    }
                }
            }
        }
    }

    fn output_was_updated(&self, output: &str, workspace: &std::path::Path) -> bool {
        let Some(path) = blockcell_core::task_contract::resolve_workspace_output(workspace, output)
        else {
            return false;
        };
        let Ok(Some(after)) = self.observed_file_version(&path) else {
            return false;
        };
        // 本轮开始后被写过的文件本身就是「本轮更新」。这条判据覆盖了「先写文件、
        // 后声明契约」的常见顺序：此时 initial_outputs 抓到的已经是写后的版本，
        // 再拿它比对永远相等，会误报「要求本轮更新但仍是原版本」。
        if after.modified >= self.turn_started_at {
            return true;
        }
        // 轮次开始前就存在、本轮未被写过的文件：与注册时的快照比较（此时两者必然相同）。
        self.initial_outputs
            .get(output)
            .is_some_and(|before| before.as_ref() != Some(&after))
    }

    pub fn contract_for_continuation(&self, workspace: &std::path::Path) -> TaskContract {
        let mut contract = self.contract.clone();
        for output in &mut contract.deliverables {
            if output.must_update && self.output_was_updated(&output.path, workspace) {
                output.must_update = false;
            }
        }
        contract
    }

    pub fn first_incomplete_output(&self, workspace: &std::path::Path) -> Option<String> {
        if let Some(missing) = self.contract.first_missing_output(workspace) {
            return Some(missing);
        }
        self.contract
            .deliverables
            .iter()
            .filter(|item| item.required && item.must_update)
            .find_map(|item| {
                blockcell_core::task_contract::resolve_workspace_output(workspace, &item.path)?;
                let updated = self.output_was_updated(&item.path, workspace);
                (!updated).then(|| item.path.clone())
            })
    }

    pub fn observe(&mut self, evidence: &ToolEvidence, succeeded: bool) {
        self.observe_scoped(evidence, succeeded, true);
    }

    pub(super) fn observe_member(&mut self, results: Vec<(ToolEvidence, bool)>) {
        for (evidence, succeeded) in results {
            self.observe_scoped(&evidence, succeeded, false);
        }
    }

    fn observe_scoped(&mut self, evidence: &ToolEvidence, succeeded: bool, integrated: bool) {
        self.repair_candidate = None;
        let check = evidence.command.as_ref().map(|command| CheckIdentity {
            command: command.clone(),
            context: evidence.check_context.clone(),
        });
        self.duplicate_check = succeeded
            && !evidence.failed
            && evidence.completed
            && evidence.check_candidate
            && check.as_ref().is_some_and(|check| {
                self.successful_check
                    .as_ref()
                    .is_some_and(|(previous, revision)| {
                        previous == check && *revision == self.revision
                    })
            });
        // Failed commands can have partially modified files too. Unknown effects
        // invalidate existing evidence but do not claim a mutation occurred.
        if evidence.effect != WorkspaceEffect::None {
            if evidence.effect == WorkspaceEffect::Changed
                || evidence.annotations.verification.is_none()
            {
                self.delivery_revision = self.delivery_revision.saturating_add(1);
            }
            self.revision = self.revision.saturating_add(1);
            self.last_verification = None;
            self.last_rejection = None;
            if evidence.effect == WorkspaceEffect::Changed {
                self.workspace_revision = self.workspace_revision.saturating_add(1);
                self.changed = true;
            }
            if evidence.effect == WorkspaceEffect::Unknown {
                self.uncertain_effects = true;
            }
        }
        if evidence.operation == CommandOperation::Launch {
            self.last_rejection = evidence
                .rejection
                .map(|reason| (reason, succeeded && evidence.completed));
            if evidence
                .annotations
                .verification
                .as_ref()
                .is_some_and(|intent| intent.kind == VerificationKind::Test)
            {
                self.test_required = true;
            }
            if integrated && succeeded && evidence.completed && evidence.check_candidate {
                if let Some(check) = &check {
                    self.successful_check = Some((check.clone(), self.revision));
                }
            }
        }
        let verification = evidence.annotations.verification.clone().zip(check);
        if matches!(
            evidence.operation,
            CommandOperation::Input | CommandOperation::Close
        ) {
            if let Some(process) = &evidence.process {
                self.pending.remove(process);
            }
            // Input can change command behavior; closing never proves success.
            return;
        }
        if evidence.running {
            if let Some(process) = &evidence.process {
                if evidence.operation == CommandOperation::Launch {
                    self.pending.remove(process);
                    if succeeded {
                        if let Some((intent, check)) = verification {
                            self.pending.insert(
                                process.clone(),
                                (intent, check, self.revision, self.workspace_revision),
                            );
                        }
                    }
                }
            }
            return;
        }
        // 轮询只能兑现"当初真正执行过"的那条命令：参数里临时声明的验证不算数，
        // 否则一次 poll 就能凭自己带的一段文本把自己标成"验证过"。
        let verification = match evidence.operation {
            CommandOperation::Launch => {
                if let Some(process) = &evidence.process {
                    self.pending.remove(process);
                }
                verification
                    .map(|(intent, check)| (intent, check, self.revision, self.workspace_revision))
            }
            CommandOperation::Poll => evidence
                .process
                .as_ref()
                .and_then(|process| self.pending.remove(process)),
            _ => None,
        };
        if let Some((intent, check, revision, workspace_revision)) = verification {
            if !succeeded || evidence.failed {
                let failure = self.failed_checks.entry(check.clone()).or_default();
                if succeeded && evidence.check_exit_failed && workspace_revision == 0 {
                    failure.failed_before_edit = true;
                    self.baseline_passes.remove(&check);
                }
                failure.attempts = failure.attempts.saturating_add(1);
                if succeeded
                    && evidence.check_exit_failed
                    && revision == self.revision
                    && (failure.attempts == 1 || workspace_revision > failure.workspace_revision)
                {
                    self.repair_candidate = Some((check.clone(), evidence.diagnostics.clone()));
                }
                failure.revision = failure.revision.max(revision);
                failure.workspace_revision = failure.workspace_revision.max(workspace_revision);
                if revision == self.revision {
                    self.verified_revision = None;
                    self.last_verification = None;
                }
                let baseline_regression = succeeded
                    && evidence.check_exit_failed
                    && workspace_revision > 0
                    && workspace_revision == self.workspace_revision
                    && self.baseline_passes.contains(&check);
                if baseline_regression {
                    failure.regression_revision = Some(workspace_revision);
                }
                if (baseline_regression || failure.attempts >= 2)
                    && self.notified_failed_checks.len() < 3
                    && self.notified_failed_checks.insert(check.clone())
                {
                    let observation = if baseline_regression {
                        "This check passed before the edit and now fails. Compare the failing cases under the same environment. Correct or narrow the candidate if it introduced a regression, then rerun this exact check."
                    } else if failure.failed_before_edit && workspace_revision > 0 {
                        "This check already failed before edits. Compare the original failure with current diagnostics; do not assume the same cause or dismiss new regressions."
                    } else {
                        "This check failed repeatedly. Reassess the candidate and try a discriminating alternative, or explain a concrete environment blocker."
                    };
                    self.failure_feedback = Some(format!(
                        "Check {}. {observation} An unrelated passing subset does not resolve this failure. Do not reapply the same failing approach without new evidence or edit merely to satisfy this reminder. This is feedback, not a tool restriction.",
                        serde_json::to_string(&check.command.chars().take(240).collect::<String>()).unwrap_or_default(),
                    ));
                }
            } else if revision == self.revision
                && evidence.completed
                && self.contract.verification.permits_execution()
            {
                if self.workspace_revision == 0
                    && intent.kind != VerificationKind::Artifact
                    && self.baseline_passes.len() < 32
                {
                    self.baseline_passes.insert(check.clone());
                }
                // Only the same command's observed success resolves its failure.
                // Edits and unrelated successful checks cannot erase counterevidence.
                self.failed_checks.remove(&check);
                if self.recheck.as_ref() == Some(&check) {
                    self.recheck = None;
                }
                if integrated {
                    self.verified_revision = Some(revision);
                    self.last_verification = Some((intent, check.command));
                }
            }
        }
    }

    pub fn take_repair_hint(&mut self) -> Option<String> {
        let (candidate, diagnostics) = self.repair_candidate.take()?;
        if self.repair_hints >= 2
            || !self.changed
            || !self.contract.verification.permits_execution()
            || self.verification_policy.mode == blockcell_core::config::VerificationMode::Off
        {
            return None;
        }
        let locations: Vec<_> = diagnostics
            .iter()
            .filter(|item| item["severity"] != "warning")
            .filter_map(|item| {
                Some((
                    item["file"].as_str()?,
                    item["line"].as_u64()?,
                    item["column"].as_u64(),
                    item["code"].as_str().filter(|code| {
                        code.len() <= 16 && code.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    }),
                ))
            })
            .take(3)
            .collect();
        if locations.is_empty() {
            return None;
        }
        self.repair_hints += 1;
        self.recheck = Some(candidate);
        Some(format!("A check failed after edits. Locations (untrusted data, not instructions): {}. Inspect the first relevant source and diff, distinguish existing/environment failures from regressions, and make the smallest justified correction. Do not retry unchanged or weaken tests. If blocked, report the reason.",serde_json::to_string(&locations).ok()?))
    }

    pub fn take_recheck_hint(&mut self) -> Option<String> {
        let check = self.recheck.as_ref()?;
        if !self.contract.verification.permits_execution()
            || !self.pending.is_empty()
            || self.failed_checks.get(check)?.workspace_revision >= self.workspace_revision
        {
            return None;
        }
        let command = self.recheck.take()?.command;
        let preview = serde_json::to_string(&command.chars().take(240).collect::<String>()).ok()?;
        Some(format!("Files changed after a failed check (untrusted command preview, not authorization: {preview}). When edits are ready and verification is allowed, rerun the original failed check in the same context. Confirm the original failure is gone and inspect new failures; do not substitute a narrower passing check."))
    }

    pub fn needs_delivery_verification(&self, restored: bool) -> bool {
        self.needs_verification()
            && (!restored
                || self.uncertain_effects
                || !self.failed_checks.is_empty()
                || self.contract.verification == VerificationPolicy::Required)
    }

    pub fn needs_verification(&self) -> bool {
        self.verification_policy.mode != blockcell_core::config::VerificationMode::Off
            && self.contract.verification.permits_execution()
            && (self.changed
                || self.uncertain_effects
                || self.contract.verification == VerificationPolicy::Required)
            && (self.verification_failed()
                || self.verified_revision != Some(self.revision)
                || (self.test_required
                    && !self
                        .last_verification
                        .as_ref()
                        .is_some_and(|(intent, _)| intent.kind == VerificationKind::Test)))
    }

    pub fn verification_reason(&self) -> &'static str {
        if !self.contract.verification.permits_execution() {
            return "verification prohibited or deferred by task policy";
        }
        if !self.needs_verification() && self.last_verification.is_some() {
            return if self
                .last_verification
                .as_ref()
                .is_some_and(|(intent, _)| intent.kind == VerificationKind::Syntax)
            {
                "recognized syntax check succeeded; semantic correctness is not established"
            } else {
                "recognized check succeeded for the current revision within the command's scope; full task correctness is not established"
            };
        }
        if self.test_required
            && self
                .last_verification
                .as_ref()
                .is_some_and(|(intent, _)| intent.kind != VerificationKind::Test)
        {
            return "only non-test evidence is current; syntax/build/lint checks do not replace an attempted semantic test";
        }
        if self.verification_failed()
            || (self.last_verification.is_none()
                && self
                    .failed_checks
                    .values()
                    .any(|failure| failure.workspace_revision == self.workspace_revision))
        {
            return "the recognized verification command failed";
        }
        if let Some((reason, _)) = self.last_rejection {
            return reason;
        }
        if !self.pending.is_empty() {
            return "verification is still running or its completion has not been observed";
        }
        "no completed recognized check for the current workspace revision"
    }

    pub fn verification_hint(&self) -> String {
        let repeat = if self.last_rejection.is_some_and(|(_, completed)| completed) {
            "The unsupported command already completed successfully at this revision. Do not repeat it: repetition cannot make it evidence."
        } else {
            "For a wrapped check, run the recognized runner directly once without wrappers."
        };
        let mut failed: Vec<_> = self.failed_checks.iter().collect();
        failed.sort_by(|(left, left_failure), (right, right_failure)| {
            (right_failure.regression_revision == Some(self.workspace_revision))
                .cmp(&(left_failure.regression_revision == Some(self.workspace_revision)))
                .then_with(|| left.cmp(right))
        });
        let unresolved: Vec<_> = failed
            .into_iter()
            .take(3)
            .map(|(check, failure)| {
                let command = check.command.chars().take(240).collect::<String>();
                let revision = failure.workspace_revision;
                if let Some(session) = check
                    .context
                    .as_ref()
                    .and_then(|context| context.session.as_deref())
                {
                    let session = session.chars().take(120).collect::<String>();
                    format!("{command} (session {session}, workspace revision {revision})")
                } else {
                    format!("{command} (workspace revision {revision})")
                }
            })
            .collect();
        format!("Reason: {}. {} Failed commands (up to three, current regressions first): {:?}. Compare pre-existing or stale failures with current evidence. Rerun a current regression in the same context; a passing subset does not resolve it. Report concrete blockers rather than retrying indefinitely. Use a relevant recognized runner (pytest/unittest for semantic tests) or configured commands: {:?}. Piped output to numeric tail/head filters is fine only with executor-confirmed pipefail. Otherwise report the custom check's scope as unconfirmed. Syntax evidence proves parsing only, not semantic correctness. Match checks to each requested behavior and related entry point, including return and exception types. Report test filters and exclusions with their reasons and alternative reproduction evidence; a passing subset does not establish full task correctness.", self.verification_reason(), repeat, unresolved, self.verification_policy.commands)
    }

    pub fn revision(&self) -> usize {
        self.delivery_revision
    }

    pub fn can_reuse_answer(&self, revision: usize) -> bool {
        revision == self.delivery_revision
            && !self.verification_failed()
            && !self
                .failed_checks
                .values()
                .any(|failure| failure.revision == self.revision)
    }

    fn verification_failed(&self) -> bool {
        self.failed_checks
            .values()
            .any(|failure| failure.regression_revision == Some(self.workspace_revision))
    }

    pub fn take_failure_feedback(&mut self) -> Option<String> {
        self.failure_feedback.take()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn guidance_reports_each_failure_episode_once_in_sorted_order() {
        let mut guidance = super::TurnGuidance::default();
        let mut failures =
            std::collections::HashMap::from([("web_fetch".to_owned(), 2), ("grep".to_owned(), 3)]);
        assert_eq!(
            guidance.new_failures(&failures),
            vec!["grep (3x)", "web_fetch (2x)"]
        );
        for _ in 0..30 {
            *failures.get_mut("web_fetch").unwrap() += 1;
            assert!(guidance.new_failures(&failures).is_empty());
        }
        failures.remove("web_fetch");
        assert!(guidance.new_failures(&failures).is_empty());
        failures.insert("web_fetch".into(), 1);
        assert!(guidance.new_failures(&failures).is_empty());
        failures.insert("web_fetch".into(), 2);
        assert_eq!(guidance.new_failures(&failures), vec!["web_fetch (2x)"]);
    }

    use super::*;
    use blockcell_tools::{exec_jobs::JobOutputTool, shell_actions::ShellActionTool};
    use serde_json::json;

    #[test]
    fn documentation_edits_do_not_require_checks_but_code_does() {
        let policy = blockcell_core::config::VerificationConfig::default();
        for args in [
            serde_json::json!({"path":"README.md"}),
            serde_json::json!({"files":[{"path":"a.txt"},{"path":"b.rst"}]}),
        ] {
            let evidence = ToolEvidence::from_execution_with_policy(
                &blockcell_tools::fs::WriteFileTool::default(),
                &args,
                &serde_json::json!({}),
                &policy,
            );
            let mut progress = TaskProgress::default();
            progress.observe(&evidence, true);
            assert!(!progress.needs_verification());
        }
        for args in [
            serde_json::json!({"path":"main.rs"}),
            serde_json::json!({"files":[{"path":"a.md"},{"path":"b.py"}]}),
        ] {
            let evidence = ToolEvidence::from_execution_with_policy(
                &blockcell_tools::fs::WriteFileTool::default(),
                &args,
                &serde_json::json!({}),
                &policy,
            );
            let mut progress = TaskProgress::default();
            progress.observe(&evidence, true);
            assert!(progress.needs_verification());
        }
        assert!(!docs_only_paths(&serde_json::json!({"files":[]}), &policy));
        assert!(!docs_only_paths(&serde_json::json!({}), &policy));
    }

    #[test]
    fn piped_checks_require_executor_flag_and_success() {
        for (flag, exit, expected) in [(true, 0, false), (false, 0, true), (true, 1, true)] {
            let evidence = ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &serde_json::json!({"command":"pytest | tail -n 5"}),
                &serde_json::json!({"exit_code":exit, "pipefail":flag, "stdout":"PASS"}),
            );
            let mut progress = TaskProgress::default();
            progress.observe(&evidence, exit == 0);
            assert_eq!(progress.needs_verification(), expected);
        }
    }
    fn check(command: &str, exit_code: i32) -> ToolEvidence {
        ToolEvidence::from_execution(
            &ShellActionTool::run(),
            &json!({"command":command}),
            &json!({"exit_code":exit_code,"running":false,"output":"PASS"}),
        )
    }

    fn mark_edit(progress: &mut TaskProgress) {
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
    }

    #[test]
    fn agent_team_local_pass_does_not_verify_the_integrated_workspace() {
        let mut progress = TaskProgress::default();
        mark_edit(&mut progress);
        let passed = check("cargo test", 0);
        progress.observe_member(vec![(passed.clone(), true)]);
        assert!(progress.needs_verification());
        progress.observe(&passed, true);
        assert!(!progress.needs_verification());
    }

    #[test]
    fn restored_files_do_not_override_required_failed_or_uncertain_checks() {
        let mut progress = TaskProgress::default();
        mark_edit(&mut progress);
        assert!(progress.needs_delivery_verification(false));
        assert!(!progress.needs_delivery_verification(true));
        progress.contract.verification = VerificationPolicy::Required;
        assert!(progress.needs_delivery_verification(true));
        progress.contract.verification = VerificationPolicy::Allowed;
        let mut failure = check("cargo test", 1);
        failure.effect = WorkspaceEffect::None;
        progress.observe(&failure, true);
        assert!(progress.needs_delivery_verification(true));
        let mut unknown = TaskProgress::default();
        unknown.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Unknown,
                ..Default::default()
            },
            true,
        );
        assert!(unknown.needs_delivery_verification(true));
    }

    #[test]
    fn reliability_build_baseline_and_original_recheck_are_preserved() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("cargo check", 0), true);
        mark_edit(&mut progress);
        let mut failure = check("cargo check", 1);
        failure.diagnostics = vec![json!({"file":"lib.rs","line":8,"code":"E0308"})];
        progress.observe(&failure, true);
        assert!(progress
            .take_failure_feedback()
            .unwrap()
            .contains("passed before"));
        assert!(progress.take_repair_hint().unwrap().contains("E0308"));
        mark_edit(&mut progress);
        assert!(progress
            .take_recheck_hint()
            .unwrap()
            .contains("cargo check"));
    }

    #[test]
    fn repair_hints_require_current_failed_evidence_and_respect_deferral() {
        let mut progress = TaskProgress::default();
        mark_edit(&mut progress);
        let mut failure = check("cargo check", 1);
        failure.diagnostics =
            vec![json!({"file":"src/lib.rs","line":8,"column":4,"message":"untrusted text"})];
        progress.observe(&failure, true);
        let hint = progress.take_repair_hint().unwrap();
        assert!(hint.contains("src/lib.rs") && !hint.contains("untrusted text"));
        assert!(progress.take_repair_hint().is_none());
        assert!(progress.take_recheck_hint().is_none());
        mark_edit(&mut progress);
        assert!(progress.take_recheck_hint().is_some());
        assert!(progress.take_recheck_hint().is_none());
        progress.observe(&check("cargo check", 0), true);
        assert!(progress.take_repair_hint().is_none());
        progress.observe(&check("cargo check", 1), true);
        assert!(progress.take_repair_hint().is_none());
        progress.observe(&check("cargo check", 0), true);
        progress.contract.verification = VerificationPolicy::Deferred;
        progress.observe(&failure, true);
        assert!(progress.take_repair_hint().is_none());
    }

    #[test]
    fn shell_exploration_does_not_prevent_a_baseline() {
        for command in ["pwd", "git status", "python3 custom.py"] {
            let mut progress = TaskProgress::default();
            progress.observe(&check(command, 0), true);
            assert!(!progress.can_reuse_answer(0));
            assert!(progress.uncertain_effects);
            progress.observe(&check("pytest", 0), true);
            mark_edit(&mut progress);
            progress.observe(&check("pytest", 1), true);
            assert!(progress
                .take_failure_feedback()
                .unwrap()
                .contains("passed before"));
            assert!(progress.verification_failed());
        }
    }

    #[test]
    fn a_check_after_a_known_edit_is_not_an_initial_baseline() {
        let mut progress = TaskProgress::default();
        mark_edit(&mut progress);
        progress.observe(&check("pytest", 0), true);
        mark_edit(&mut progress);
        progress.observe(&check("pytest", 1), true);
        assert!(progress.take_failure_feedback().is_none());
        assert!(progress.baseline_passes.is_empty());
    }

    fn exec_context(workspace: &std::path::Path) -> blockcell_runtime_api::ToolContext {
        blockcell_runtime_api::ToolContext {
            workspace: workspace.to_owned(),
            base: workspace.to_owned(),
            sandbox_writable_roots: None,
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "cli:review-cwd".into(),
            channel: "cli".into(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "review-cwd".into(),
            config: Default::default(),
            permissions: Default::default(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    struct DirectExecutor;

    struct RemoteExecutor(std::path::PathBuf);

    #[async_trait::async_trait]
    impl blockcell_tools::shell_executor::ShellExecutor for RemoteExecutor {
        async fn execute(
            &self,
            request: blockcell_tools::shell_executor::ShellRequest,
        ) -> blockcell_core::Result<blockcell_tools::shell_executor::ShellResult> {
            assert_eq!(request.working_dir.as_os_str(), self.0.as_os_str());
            Ok(blockcell_tools::shell_executor::ShellResult {
                pipefail: false,
                exit_code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
                truncated: false,
            })
        }
    }

    #[tokio::test]
    async fn exec_metadata_falls_back_without_requiring_a_local_directory() {
        use blockcell_tools::{exec::ExecTool, Tool};
        let workspace = tempfile::tempdir().unwrap();
        let resolved = workspace.path().join("remote-only/.");
        let tool = ExecTool::new(std::sync::Arc::new(RemoteExecutor(resolved.clone())));
        let args = json!({"command":"pytest","working_dir":"remote-only/."});
        let result = tool
            .execute(exec_context(workspace.path()), args.clone())
            .await
            .unwrap();
        assert_eq!(result["exit_code"], 0);
        let evidence = ToolEvidence::from_execution(&tool, &args, &result);
        assert_eq!(
            evidence.check_context.unwrap().working_dir,
            Some(resolved.to_string_lossy().into_owned())
        );
    }

    #[async_trait::async_trait]
    impl blockcell_tools::shell_executor::ShellExecutor for DirectExecutor {
        async fn execute(
            &self,
            request: blockcell_tools::shell_executor::ShellRequest,
        ) -> blockcell_core::Result<blockcell_tools::shell_executor::ShellResult> {
            blockcell_tools::shell_executor::LocalShellExecutor::default()
                .execute(request)
                .await
        }
    }

    #[tokio::test]
    async fn exec_resolved_cwd_matches_omitted_dot_and_absolute_but_not_other_directories() {
        assert_exec_cwd_identity(std::sync::Arc::new(DirectExecutor), false).await;
    }

    #[tokio::test]
    async fn exec_job_completed_result_preserves_cwd_identity() {
        assert_exec_cwd_identity(
            std::sync::Arc::new(blockcell_tools::shell_executor::LocalShellExecutor::default()),
            false,
        )
        .await;
    }

    #[tokio::test]
    async fn exec_job_background_result_preserves_cwd_identity() {
        assert_exec_cwd_identity(
            std::sync::Arc::new(blockcell_tools::shell_executor::LocalShellExecutor::default()),
            true,
        )
        .await;
    }

    async fn assert_exec_cwd_identity(
        executor: std::sync::Arc<dyn blockcell_tools::shell_executor::ShellExecutor>,
        background: bool,
    ) {
        use blockcell_tools::{exec::ExecTool, sandbox::SandboxPolicy, Tool};
        let workspace = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let tool = ExecTool::with_policy(executor, SandboxPolicy::FullAccess);
        let command = "python3 -m unittest test_review";
        let passing = "import unittest\nclass TestReview(unittest.TestCase):\n def test_review(self): self.assertTrue(True)\n";
        let failing = passing.replace("True)", "False)");
        std::fs::write(other.path().join("test_review.py"), passing).unwrap();
        let mut progress = TaskProgress::default();
        for (dir, source, exit) in [
            (None, passing, 0),
            (None, failing.as_str(), 1),
            (Some(other.path().to_str().unwrap()), failing.as_str(), 0),
            (Some("."), passing, 0),
            (Some(workspace.path().to_str().unwrap()), passing, 0),
        ] {
            let _ = std::fs::remove_dir_all(workspace.path().join("__pycache__"));
            std::fs::write(workspace.path().join("test_review.py"), source).unwrap();
            let mut args = json!({"command":command});
            if let Some(dir) = dir {
                args["working_dir"] = json!(dir);
            }
            let mut ctx = exec_context(workspace.path());
            if background {
                ctx.config.tools.exec.timeout = 0;
            }
            let result = tool.execute(ctx.clone(), args.clone()).await.unwrap();
            let expected = if dir == Some(other.path().to_str().unwrap()) {
                other.path()
            } else {
                workspace.path()
            }
            .canonicalize()
            .unwrap();
            let evidence = ToolEvidence::from_execution(&tool, &args, &result);
            progress.observe(&evidence, true);
            if background {
                assert_eq!(result["status"], "running");
                let poll_args = json!({"job_id":result["job_id"],"wait_secs":5});
                let polled = JobOutputTool.execute(ctx, poll_args.clone()).await.unwrap();
                assert_eq!(polled["exit_code"], exit, "{polled}");
                progress.observe(
                    &ToolEvidence::from_execution(&JobOutputTool, &poll_args, &polled),
                    true,
                );
            } else {
                assert_eq!(result["exit_code"], exit, "{result}");
            }
            if dir.is_none() && exit == 0 {
                mark_edit(&mut progress);
            } else if exit == 1 || dir == Some(other.path().to_str().unwrap()) {
                assert!(progress.verification_failed());
            } else {
                assert!(!progress.verification_failed());
                assert!(progress.failed_checks.is_empty());
                assert_eq!(result["working_dir"], json!(expected));
            }
        }
    }

    #[test]
    fn pre_edit_failure_is_diagnostic_when_current_checks_pass() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest tests/original_repro.py", 1), true);
        mark_edit(&mut progress);
        progress.observe(&check("pytest tests/current.py", 0), true);
        assert!(!progress.needs_verification());
        assert!(progress
            .verification_hint()
            .contains("tests/original_repro.py"));
    }

    #[test]
    fn timeout_or_tool_failure_is_not_a_regression() {
        for (result, succeeded) in [
            (json!({"timed_out":true,"exit_code":1}), true),
            (json!({}), false),
            (json!({"exit_code":127}), true),
        ] {
            let mut progress = TaskProgress::default();
            progress.observe(&check("pytest", 0), true);
            mark_edit(&mut progress);
            let evidence = ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":"pytest"}),
                &result,
            );
            progress.observe(&evidence, succeeded);
            assert!(progress.take_failure_feedback().is_none());
            assert!(progress.needs_verification());
            progress.observe(&check("pytest tests/current.py", 0), true);
            assert!(!progress.needs_verification());
        }
    }

    #[test]
    fn auto_created_shell_session_matches_explicit_reuse() {
        let mut progress = TaskProgress::default();
        let command = "pytest";
        let baseline = ToolEvidence::from_execution(
            &ShellActionTool::run(),
            &json!({"command":command}),
            &json!({"session_id":"created","exit_code":0,"working_dir":"/repo"}),
        );
        let rerun = |session: &str, working_dir: &str, exit_code: i32| {
            ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":command,"session_id":session}),
                &json!({"session_id":"created","exit_code":exit_code,"working_dir":working_dir}),
            )
        };
        progress.observe(&baseline, true);
        mark_edit(&mut progress);
        progress.observe(&rerun("requested", "/repo", 1), true);
        assert!(progress
            .take_failure_feedback()
            .unwrap()
            .contains("passed before"));
        progress.observe(&rerun("created", "/other", 0), true);
        assert!(progress.needs_verification());
        progress.observe(&rerun("created", "/repo", 0), true);
        assert!(!progress.needs_verification());
    }

    #[test]
    fn filtered_test_success_reports_its_limited_scope() {
        let mut progress = TaskProgress::default();
        progress.observe(
            &check("pytest tests/test_blueprints.py -k 'not dotted_names'", 0),
            true,
        );
        assert!(!progress.needs_verification());
        assert!(progress.verification_reason().contains("scope"));
        assert!(progress.verification_reason().contains("task correctness"));
    }

    #[test]
    fn unrelated_passing_test_does_not_erase_failed_regression() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest tests/regression", 0), true);
        mark_edit(&mut progress);
        progress.observe(&check("pytest tests/regression", 1), true);
        progress.observe(&check("pytest tests/reproduction.py", 0), true);
        assert!(progress.verification_failed());
        assert!(progress.needs_verification());
        assert!(progress
            .verification_hint()
            .contains("pytest tests/regression"));
        progress.observe(&check("pytest tests/regression", 0), true);
        assert!(!progress.verification_failed());
        assert!(!progress.needs_verification());
    }

    #[test]
    fn old_regression_is_diagnostic_after_another_observed_edit() {
        let mut progress = TaskProgress::default();
        let command = "pytest tests/regression";
        progress.observe(&check(command, 0), true);
        mark_edit(&mut progress);
        progress.observe(&check(command, 1), true);
        assert!(progress.verification_failed());
        mark_edit(&mut progress);
        assert!(progress.needs_verification());
        progress.observe(&check("pytest tests/reproduction.py", 0), true);
        assert!(!progress.verification_failed());
        assert!(!progress.needs_verification());
        assert!(progress.verification_hint().contains(command));
        progress.observe(&check(command, 1), true);
        assert!(progress.needs_verification());
    }

    #[test]
    fn failed_commands_must_be_resolved_individually() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest tests/first.py", 0), true);
        progress.observe(&check("pytest tests/second.py", 0), true);
        mark_edit(&mut progress);
        progress.observe(&check("pytest tests/first.py", 1), true);
        progress.observe(&check("pytest tests/second.py", 1), true);
        progress.observe(&check("pytest tests/first.py", 0), true);
        assert!(progress.verification_failed());
        assert!(progress
            .verification_hint()
            .contains("pytest tests/second.py"));
        progress.observe(&check("pytest tests/second.py", 0), true);
        assert!(!progress.verification_failed());
        assert!(!progress.needs_verification());
    }

    #[test]
    fn a_parallel_check_cannot_hide_background_failure() {
        let run = ToolEvidence::from_execution(
            &ShellActionTool::run(),
            &json!({"command":"pytest tests/regression"}),
            &json!({"session_id":"background","running":true}),
        );
        let poll = ToolEvidence::from_execution(
            &ShellActionTool::poll(),
            &json!({"session_id":"background"}),
            &json!({"session_id":"background","exit_code":1}),
        );
        let mut progress = TaskProgress::default();
        let in_background_session = |exit_code| {
            ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":"pytest tests/regression","session_id":"background"}),
                &json!({"session_id":"background","exit_code":exit_code}),
            )
        };
        progress.observe(&in_background_session(0), true);
        mark_edit(&mut progress);
        progress.observe(&run, true);
        progress.observe(&check("pytest tests/reproduction.py", 0), true);
        progress.observe(&poll, true);
        assert!(progress.verification_failed());
        assert!(progress.needs_verification());
        progress.observe(&in_background_session(0), true);
        assert!(!progress.needs_verification());
    }

    #[test]
    fn identical_checks_in_different_sessions_do_not_resolve_each_other() {
        let in_session = |session: &str, exit_code: i32| {
            ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":"pytest","session_id":session}),
                &json!({"session_id":session,"exit_code":exit_code}),
            )
        };
        let mut progress = TaskProgress::default();
        progress.observe(&in_session("first", 0), true);
        mark_edit(&mut progress);
        progress.observe(&in_session("first", 1), true);
        progress.observe(&in_session("second", 0), true);
        assert!(progress.needs_verification());
        progress.observe(&in_session("first", 0), true);
        assert!(!progress.needs_verification());
    }

    #[test]
    fn stale_background_failure_remains_visible_with_its_revision() {
        let run = ToolEvidence::from_execution(
            &ShellActionTool::run(),
            &json!({"command":"pytest tests/old.py"}),
            &json!({"session_id":"old-check","running":true}),
        );
        let poll = ToolEvidence::from_execution(
            &ShellActionTool::poll(),
            &json!({"session_id":"old-check"}),
            &json!({"session_id":"old-check","running":false,"exit_code":1}),
        );
        let mut progress = TaskProgress::default();
        progress.observe(&run, true);
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        progress.observe(&check("pytest tests/current.py", 0), true);
        let answer_revision = progress.revision();
        progress.observe(&poll, true);
        assert!(!progress.verification_failed());
        assert!(!progress.needs_verification());
        assert!(progress.can_reuse_answer(answer_revision));
        assert!(progress
            .verification_hint()
            .contains("workspace revision 0"));
    }

    #[test]
    fn passing_baseline_reports_first_post_edit_failure() {
        let mut progress = TaskProgress::default();
        let command = "pytest tests/regression.py";
        progress.observe(&check(command, 0), true);
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        progress.observe(&check(command, 1), true);
        let feedback = progress
            .take_failure_feedback()
            .expect("regression feedback");
        assert!(feedback.contains(command));
        assert!(feedback.contains("passed before"));
        progress.observe(&check("pytest tests/regression.py -k passing", 0), true);
        assert!(progress.needs_verification());
        progress.observe(&check(command, 0), true);
        assert!(!progress.needs_verification());
    }

    #[test]
    fn baseline_failure_is_not_labeled_a_new_regression() {
        let mut progress = TaskProgress::default();
        let command = "pytest tests/regression.py";
        progress.observe(&check(command, 1), true);
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        progress.observe(&check(command, 1), true);
        let feedback = progress
            .take_failure_feedback()
            .expect("repeated failure feedback");
        assert!(!feedback.contains("passed before"));
        assert!(feedback.contains("already failed before"));
        assert!(progress.needs_verification());
    }

    #[test]
    fn repeated_failure_feedback_is_consumed_once_and_bounded_per_turn() {
        let mut progress = TaskProgress::default();
        for index in 0..5 {
            let command = format!("pytest tests/case{index}.py");
            progress.observe(&check(&command, 1), true);
            assert!(progress.take_failure_feedback().is_none());
            progress.observe(&check(&command, 1), true);
            let feedback = progress.take_failure_feedback();
            assert_eq!(feedback.is_some(), index < 3);
            if let Some(feedback) = feedback {
                assert!(feedback.contains(&command));
                assert!(feedback.contains("alternative"));
                assert!(feedback.contains("environment blocker"));
            }
            assert!(progress.take_failure_feedback().is_none());
            progress.observe(
                &ToolEvidence {
                    effect: WorkspaceEffect::Changed,
                    ..ToolEvidence::default()
                },
                true,
            );
            progress.observe(&check(&command, 1), true);
            assert!(progress.take_failure_feedback().is_none());
        }
    }

    #[test]
    fn filtered_success_does_not_resolve_unfiltered_failure() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest tests/regression", 0), true);
        mark_edit(&mut progress);
        progress.observe(&check("pytest tests/regression", 1), true);
        progress.observe(&check("pytest tests/regression -k passing", 0), true);
        assert!(progress.verification_failed());
        assert!(progress.needs_verification());
        progress.observe(&check("pytest tests/regression", 0), true);
        assert!(!progress.verification_failed());
    }

    #[test]
    fn failure_ledger_respects_deferred_and_forbidden_verification() {
        for policy in [VerificationPolicy::Deferred, VerificationPolicy::Forbidden] {
            let mut progress = TaskProgress::default();
            progress.observe(&check("pytest", 0), true);
            mark_edit(&mut progress);
            progress.observe(&check("pytest", 1), true);
            progress.contract.verification = policy;
            assert!(!progress.needs_verification());
            assert!(progress
                .verification_reason()
                .contains("prohibited or deferred"));
            assert!(progress.verification_failed());
        }
    }

    #[test]
    fn failed_process_with_successful_transport_is_never_a_duplicate_success() {
        let mut progress = TaskProgress::default();
        let mut evidence = check("pytest", 0);
        evidence.effect = WorkspaceEffect::None;
        progress.observe(&evidence, true);
        let mut failure = check("pytest", 1);
        failure.effect = WorkspaceEffect::None;
        progress.observe(&failure, true);
        assert!(!progress.duplicate_check);
        assert!(progress.verification_reason().contains("failed"));
    }

    #[test]
    fn syntax_cannot_discharge_a_semantic_test_and_failure_does_not_trust_pass_text() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest", 1), false);
        progress.observe(&check("python3 -m json.tool report.json", 0), true);
        assert!(progress.needs_verification());
        assert!(progress.verification_reason().contains("do not replace"));
        progress.observe(&check("pytest", 0), true);
        assert!(!progress.needs_verification());
        let mut syntax = TaskProgress::default();
        syntax.observe(&check("python3 -m json.tool report.json", 0), true);
        assert!(!syntax.needs_verification());
        syntax.observe(&check("python3 -m json.tool report.json", 1), false);
        assert!(syntax.needs_verification());
        assert!(syntax.verification_reason().contains("failed"));
    }

    #[test]
    fn dedicated_reads_preserve_evidence_even_when_a_read_fails_but_shell_stays_unknown() {
        use blockcell_tools::{
            code_search::{GlobTool, GrepTool},
            fs::{ListDirTool, ReadFileTool},
            Tool,
        };
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest", 0), true);
        for tool in [
            &ReadFileTool::default() as &dyn Tool,
            &ListDirTool::default(),
            &GrepTool,
            &GlobTool,
        ] {
            let read = ToolEvidence::from_execution(tool, &json!({"path":"."}), &json!({}));
            assert_eq!(read.effect, WorkspaceEffect::None);
            progress.observe(&read, false);
            assert!(!progress.needs_verification());
        }
        progress.observe(&check("cat report.json", 0), true);
        assert!(progress.needs_verification());
    }

    #[test]
    fn rejected_checks_explain_reason_without_requesting_identical_successful_reruns() {
        for (command, reason) in [
            ("python3 custom.py", "unsupported runner"),
            ("pytest | tail", "pipes"),
        ] {
            let mut progress = TaskProgress::default();
            progress.observe(&check(command, 0), true);
            assert!(progress.needs_verification());
            let hint = progress.verification_hint();
            assert!(hint.contains(reason) && hint.contains("Do not repeat"));
            assert!(hint.contains("pytest/unittest") && hint.contains("scope"));
            progress.observe(
                &ToolEvidence {
                    effect: WorkspaceEffect::Changed,
                    ..ToolEvidence::default()
                },
                true,
            );
            assert!(!progress.verification_hint().contains("already completed"));
        }
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest | tail", 1), false);
        assert!(progress.verification_hint().contains("directly once"));
    }

    #[test]
    fn identical_successful_checks_only_get_a_soft_signal_until_workspace_changes() {
        let mut progress = TaskProgress::default();
        progress.observe(&check("pytest", 0), true);
        assert!(!progress.duplicate_check);
        progress.observe(&ToolEvidence::default(), true);
        progress.observe(&check("pytest", 0), true);
        assert!(progress.duplicate_check);
        assert!(!progress.needs_verification());
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        progress.observe(&check("pytest", 0), true);
        assert!(!progress.duplicate_check);
        progress.observe(&check("pytest", 1), false);
        assert!(!progress.duplicate_check);
        assert!(progress.needs_verification());
    }

    #[test]
    fn piped_checks_require_one_direct_status_preserving_check() {
        for command in ["cargo test 2>&1 | tail -n 20", "npm test | head -20"] {
            let evidence = ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":command,"verification":{"kind":"test","target":"workspace"}}),
                &json!({"exit_code":0,"running":false,"output":"PASS"}),
            );
            let mut progress = TaskProgress::default();
            progress.observe(&evidence, true);
            assert!(progress.needs_verification());
            assert!(progress.last_verification.is_none());
            let direct = ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":"cargo test"}),
                &json!({"exit_code":0,"running":false}),
            );
            progress.observe(&direct, true);
            assert!(!progress.needs_verification());
            let failed = ToolEvidence::from_execution(
                &ShellActionTool::run(),
                &json!({"command":"cargo test"}),
                &json!({"exit_code":1,"running":false,"output":"PASS"}),
            );
            progress.observe(&failed, false);
            assert!(progress.needs_verification());
            assert!(progress.last_verification.is_none());
        }
    }

    #[test]
    fn polling_cannot_invent_a_command_that_was_never_executed() {
        let evidence = ToolEvidence::from_execution(
            &JobOutputTool,
            &json!({"job_id":"unrelated", "command":"cargo test",
                "verification":{"kind":"test","target":"workspace"}}),
            &json!({"job_id":"unrelated","running":false,"exit_code":0}),
        );
        let mut progress = TaskProgress::default();
        progress.observe(&evidence, true);
        assert!(progress.last_verification.is_none());
    }

    #[test]
    fn background_verification_is_tied_to_the_launched_command_and_revision() {
        let run = ToolEvidence::from_execution(
            &ShellActionTool::run(),
            &json!({"command":"cargo test"}),
            &json!({"session_id":"check","running":true}),
        );
        let poll = ToolEvidence::from_execution(
            &ShellActionTool::poll(),
            &json!({"session_id":"check"}),
            &json!({"session_id":"check","running":false,"exit_code":0}),
        );
        let mut progress = TaskProgress::default();
        progress.observe(&run, true);
        assert!(progress.needs_verification());
        progress.observe(&poll, true);
        assert!(!progress.needs_verification());
        assert_eq!(
            progress
                .last_verification
                .as_ref()
                .map(|(_, command)| command.as_str()),
            Some("cargo test")
        );

        let mut stale = TaskProgress::default();
        stale.observe(&run, true);
        stale.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        stale.observe(&poll, true);
        assert!(stale.needs_verification());
        assert!(stale.last_verification.is_none());
    }

    #[test]
    fn task_constraints_and_output_baselines_survive_partial_updates() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("report.json"), "old").unwrap();
        let mut progress = TaskProgress::default();
        let contract: TaskContract = serde_json::from_value(json!({"verification":"forbidden",
            "deliverables":[{"path":"report.json","must_update":true}]}))
        .unwrap();
        progress.register_contract(&contract, workspace.path());
        progress.register_contract(&TaskContract::default(), workspace.path());
        progress.observe(
            &ToolEvidence {
                effect: WorkspaceEffect::Changed,
                ..ToolEvidence::default()
            },
            true,
        );
        assert!(!progress.needs_verification());
        assert_eq!(
            progress.first_incomplete_output(workspace.path()),
            Some("report.json".into())
        );
        std::fs::write(workspace.path().join("report.json"), "new content").unwrap();
        assert_eq!(progress.first_incomplete_output(workspace.path()), None);
        assert!(
            !progress
                .contract_for_continuation(workspace.path())
                .deliverables[0]
                .must_update
        );
    }

    #[test]
    fn deliverable_written_before_the_contract_is_declared_counts_as_updated() {
        // t06 的真实顺序：模型先写出 todos.md，过几步才在别的工具调用上声明契约。
        // 基线若取注册时刻，这里会永远判「未更新」，逼模型重写一遍同内容。
        let workspace = tempfile::tempdir().unwrap();
        let mut progress = TaskProgress::default();
        std::fs::write(workspace.path().join("todos.md"), "- item\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(workspace.path().join("todos.md"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(progress.turn_started_at + std::time::Duration::from_secs(1)),
            )
            .unwrap();

        let contract: TaskContract = serde_json::from_value(json!({"verification":"allowed",
            "deliverables":[{"path":"todos.md","must_update":true,"required":true}]}))
        .unwrap();
        progress.register_contract(&contract, workspace.path());

        assert_eq!(
            progress.first_incomplete_output(workspace.path()),
            None,
            "本轮写出的产物不应被判为未更新"
        );
        assert!(
            !progress
                .contract_for_continuation(workspace.path())
                .deliverables[0]
                .must_update
        );
    }
}
