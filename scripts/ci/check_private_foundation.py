#!/usr/bin/env python3
"""Execute the default-off ADR-0038 foundation libraries without skips.

This is incremental component/receiver regression coverage, NOT H-private
qualification: the complete seven-case ADR suite and paired reference/mock wire
proof remain outstanding. Production feature defaults are unchanged.
"""
from pathlib import Path
import json
import os
import re
import signal
import subprocess
import sys
import time
import traceback

# Stricter than rust-runtime's 45-minute job limit; leave time to upload evidence.
COMMAND_TIMEOUT_SECONDS = 10 * 60
FOUNDATION_TIMEOUT_SECONDS = 25 * 60

ROOT = Path(__file__).resolve().parents[2]
REQUIRED = {
    "coglet-proto": {
        "transport::tail_publication_tests::guarded_tail_terminal_cursor_and_error_share_stream_publication_custody",
        "authority::runtime_boundary::receipt_tests::receipt_joint_grants_each_expiry_is_rechecked_before_effect",
        "authority::runtime_boundary::receipt_tests::receipt_joint_grants_hold_independent_writer_through_poll_callback",
    },
    "coglet-runtime": {
        "execution::private_store_tests::private_store_exact_owner_admission_and_cumulative_derived_exports",
        "execution::private_store_tests::private_store_ingress_never_uses_generic_enqueue",
        "execution::private_store_tests::refusal::private_store_unleased_legacy_events_are_never_deliverable",
        "execution::private_store_tests::refusal::private_store_unknown_file_origin_stays_tainted_and_unexportable",
        "execution::private_store_tests::refusal::private_store_lease_delivery_and_recovered_metadata_require_exact_current_binding",
        "device::manage_tail_tests::production_tail_wait_credit_cursor_chunks_paths_and_revocation",
        "execution::private_admission_tests::private_tail_initial_public_stream_never_upgrades_to_private_owner_authority",
        "execution::private_admission_tests::private_tail_classifies_ordered_wal_appends_owner_only_and_reopen",
        "execution::private_admission_tests::private_tail_rejects_old_append_provenance_even_when_latest_step_is_classified",
        "device::private_publication_tests::tail::private_tail_owner_bytes_cursor_and_uniform_foreign_denials",
        "device::private_publication_tests::tail::private_tail_idle_no_credit_unbind_resets_before_return",
        "device::private_publication_tests::tail::private_tail_idle_independent_authority_revoke_has_no_write_poll",
        "device::private_publication_tests::tail::private_tail_blocked_poll_unbind_drains_and_resets",
        "device::private_publication_tests::tail::private_tail_prepare_resets_blocked_stream_before_ack",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_held_cursor_unbind_drains_without_bytes",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_held_error_unbind_drains_without_bytes",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_fin_cursor_custody_and_unbind",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_fin_error_custody_and_unbind",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_fin_authorized_cursor_completes",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_fin_authorized_error_completes",
        "device::private_publication_tests::tail::terminal::private_tail_real_receiver_detached_worker_retains_reset_and_drain_custody",
        "device::private_read_tests::private_read_receiver_authenticated_owner_slice",
        "device::private_read_tests::private_action_error_unclassified_custody_refuses_owner_and_foreign",
        "device::private_publication_tests::terminal_step_publication_and_owner_status_receipt_scope_controls",
        "device::private_publication_tests::metadata::private_read_error_held_across_revoke_is_uniform_non_disclosing",
        "device::private_publication_tests::metadata::private_metadata_held_revoke_rebind_resets_without_bytes",
        "device::private_publication_tests::metadata::private_metadata_publication_requires_exact_current_method_intersection",
        "device::private_publication_tests::metadata::retained::retained_public_push_receipt_has_explicit_publication_custody",
        "device::private_publication_tests::metadata::private_status_prepare_drains_before_ack",
        "device::private_publication_tests::metadata::private_receipt_prepare_drains_before_ack",
        "execution::private_admission_tests::private_status_classification_rejects_unknown_stale_and_failed_custody",
        "execution::private_admission_tests::private_derived_files_owner_only_exact_committed_output_and_restart",
        "execution::private_admission_tests::private_derived_files_unclassified_boundary_is_sticky_after_consumption",
        "execution::private_admission_tests::private_step_code_cut_numeric_collision_refuses_retained_exports",
        "device::private_publication_tests::derived_file_read_owner_positive_and_held_revision_negative",
        "device::private_publication_tests::prepare_resets_held_derived_file_stream_before_ack",
        "device::private_publication_tests::fin_await_authorized_survives_revalidation",
    },
    "coglet-hub": {
        "kernel::private_ownership_tests::saga::acceptance::private_owner_transfer_cas_and_audit_atomic",
        "kernel::private_ownership_tests::saga::purge_acceptance::private_owner_transfer_purges_and_fences",
        "kernel::private_ownership_tests::wire_saga::read_acceptance::private_read_owner_only",
        "kernel::private_ownership_tests::wire_saga::aggregates::private_manage_owner_only",
        "kernel::private_ownership_tests::wire_saga::aggregates::private_owner_transfer_reconnect_restart",
        "kernel::private_ownership_tests::wire_saga::relay_acceptance::relay_private_owner_only",
        "kernel::private_ownership_tests::wire_saga::relay_acceptance::relay_subscription_not_authority",
        "kernel::private_ownership_tests::ownership_ack_cannot_consume_uncaptured_same_epoch_delivery",
        "kernel::private_ownership_tests::delivery::ownership_ack_token_binds_store_target_source_epoch_and_original_correlation",
        "kernel::private_ownership_tests::delivery::ownership_ack_token_delete_and_audit_failures_preserve_delivery",
        "kernel::private_ownership_tests::delivery::ownership_ack_token_reverse_transfer_cannot_rebind_old_capture",
        "kernel::private_ownership_tests::delivery::ownership_delivery_identity_is_immutable_and_reopens_without_rekey",
        "kernel::private_ownership_tests::wire_saga::native::ownership_joined_native_guest_step_receipt_owner_only_transfer_and_reopen",
        "kernel::private_ownership_tests::wire_saga::crash::ownership_joined_sigkill_incomplete_phases_authenticated_restart",
        "kernel::private_ownership_tests::wire_saga::control::ownership_authenticated_tail_cursor_hold_authorized_control",
        "kernel::private_ownership_tests::wire_saga::ownership_joined_authenticated_read_transfer_drains_before_ack",
        "kernel::private_ownership_tests::wire_saga::ownership_joined_authenticated_status_transfer_drains_before_ack",
        "kernel::private_ownership_tests::wire_saga::ownership_joined_authenticated_tail_cursor_transfer_drains_before_ack",
        "kernel::private_ownership_tests::wire_saga::ownership_joined_authenticated_tail_error_transfer_drains_before_ack",
        "kernel::private_ownership_tests::saga::ownership_joined_commit_audit_failure_keeps_real_participants_fenced",
        "kernel::private_ownership_tests::saga::ownership_joined_saga_requires_each_real_runtime_ack_after_drain",
        "kernel::private_ownership_tests::saga::ownership_joined_same_runtime_reverse_transfer_keeps_old_epochs_dead",
        "kernel::private_ownership_tests::saga::ownership_joined_saga_reopen_preserves_each_incomplete_phase",
        "kernel::private_ownership_tests::ownership_upgrade_withholds_unclassified_legacy_private_payloads",
        "kernel::private_ownership_tests::ownership_pending_transfer_blocks_participant_and_source_registration",
    },
}


def inventory(output, required):
    names = re.findall(r"^(.+): test$", output, re.MULTILINE)
    if not names or len(names) != len(set(names)) or not required <= set(names):
        duplicate = sorted({name for name in names if names.count(name) > 1})
        raise ValueError("missing, duplicate or zero foundation inventory"
                         f" (listed {len(names)}; missing {sorted(required - set(names))}; duplicate {duplicate})")
    return set(names)


def offenders(output, names):
    """Name the tests behind a refused run; for the message only, never for the verdict."""
    outcomes = re.findall(r"^test (\S+) \.\.\. (.*)$", output, re.MULTILINE)
    seen = [name for name, _ in outcomes]
    found = [f"{name}: {status}" for name, status in outcomes if status != "ok"]
    found += [f"{name}: no result" for name in sorted(names - set(seen))]
    found += [f"{name}: not expected" for name in sorted(set(seen) - names)]
    found += [f"{name}: ran twice" for name in sorted({n for n in seen if seen.count(n) > 1})]
    found += re.findall(r"^test result: .*$", output, re.MULTILINE)
    return "".join("\n" + line for line in found)


def validate_run(output, names, filtered=0):
    outcomes = re.findall(r"^test (\S+) \.\.\. (\S+)$", output, re.MULTILINE)
    summaries = re.findall(
        r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;",
        output, re.MULTILINE,
    )
    if (len(outcomes) != len(names) or {n for n, _ in outcomes} != names
            or any(status != "ok" for _, status in outcomes)
            or summaries != [(str(len(names)), "0", "0", "0", str(filtered))]):
        raise ValueError("foundation execution missing, duplicated, filtered, skipped or failed"
                         + offenders(output, names))


def progress(message):
    """Best-effort bounded console hint; raw files, not console, are evidence."""
    try:
        fd = sys.stdout.fileno()
    except (AttributeError, OSError):
        return
    try:
        blocking = os.get_blocking(fd)
        os.set_blocking(fd, False)
    except OSError:
        return
    try:
        try:
            os.write(fd, (message + "\n").encode("utf-8")[:4096])
        except OSError:
            pass
    finally:
        try:
            os.set_blocking(fd, blocking)
        except OSError:
            pass


def run_logged(label, args, *, cwd, env, evidence,
               timeout: float = COMMAND_TIMEOUT_SECONDS):
    """Retain raw, separate streams *during* execution, including partial writes.

    The child writes directly to files: no pipe/line buffering in this checker,
    no decoding before retention, and no dependency on checker exit/cleanup.
    Even SIGKILL of the checker leaves already-written bytes available to the
    existing always() artifact upload. Bytes still buffered inside a child
    cannot be recovered. Only successfully completed stdout is validated.
    """
    progress("+ " + " ".join(args))
    stdout_path = evidence / f"{label}.log"
    stderr_path = evidence / f"{label}.stderr.log"

    def terminated(signum, frame):
        raise SystemExit(128 + signum)

    # The checker runs on the main thread on our POSIX CI runners. Propagate
    # cancellation as failure, while finally kills the entire cargo/test group.
    previous = signal.signal(signal.SIGTERM, terminated)
    try:
        with stdout_path.open("wb", buffering=0) as stdout, stderr_path.open("wb", buffering=0) as stderr:
            child = subprocess.Popen(args, cwd=cwd, env=env, stdout=stdout,
                                     stderr=stderr, start_new_session=True)
            try:
                child.wait(timeout=timeout)
            finally:
                # Also close surviving descendants after a leader exits;
                # inherited regular files must not remain live writers.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                # Do not let even cleanup turn into an unbounded wait.
                child.wait(timeout=5)
        # Never bulk-replay logs to a potentially stalled console pipe.
        # Diagnostics remain separate and cannot supply validated outcomes.
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, args)
        return stdout_path.read_bytes().decode("utf-8")
    except BaseException as error:
        error.step = label  # Lets the failure report find this command's logs.
        raise
    finally:
        signal.signal(signal.SIGTERM, previous)


def write_manifest(run, evidence, counts, deadline):
    head = run("source-head", ["git", "rev-parse", "HEAD"]).strip()
    dirty = bool(run("source-status", ["git", "status", "--porcelain", "--untracked-files=no"]))
    if os.environ.get("GITHUB_ACTIONS") == "true" and dirty:
        raise ValueError("foundation CI source changed during execution")
    manifest = {"head": head, "dirty": dirty, "counts": counts, "qualification": "foundation-only; H-private withheld"}
    if time.monotonic() >= deadline:
        raise subprocess.TimeoutExpired("foundation manifest", FOUNDATION_TIMEOUT_SECONDS)
    (evidence / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    progress(json.dumps(manifest))


def main():
    evidence = Path(os.environ.get("COGLET_PRIVATE_FOUNDATION_EVIDENCE", ROOT / "target/private-foundation"))
    evidence.mkdir(parents=True, exist_ok=True)
    # A failed repeat in a reused local directory cannot retain a success claim.
    (evidence / "manifest.json").unlink(missing_ok=True)
    (evidence / "checker.failure.log").unlink(missing_ok=True)
    deadline = time.monotonic() + FOUNDATION_TIMEOUT_SECONDS
    env = dict(os.environ, CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")

    def run(label, args):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise subprocess.TimeoutExpired(args, FOUNDATION_TIMEOUT_SECONDS)
        return run_logged(label, args, cwd=ROOT, env=env, evidence=evidence,
                          timeout=min(COMMAND_TIMEOUT_SECONDS, remaining))

    # Hub builder fixtures resolve these sibling executables, even for --lib.
    run("tools", ["cargo", "build", "--locked", "-p", "coglet-transform", "--bins"])
    run("clippy", ["cargo", "clippy", "--locked", "-p", "coglet-runtime", "-p", "coglet-proto", "-p", "coglet-hub",
                   "--all-targets", "--features", "coglet-runtime/private-ownership-foundation,coglet-hub/private-ownership-foundation",
                   "--", "-D", "warnings"])
    counts = {}
    for package, required in REQUIRED.items():
        base = ["cargo", "test", "--locked", "-p", package, "--lib"]
        if package != "coglet-proto":
            base += ["--features", "private-ownership-foundation"]
        # Artifact-only scoped-memory qualifications are ignored and unrelated
        # to this ADR-0038 inventory. Exclude the same module from list and run;
        # every required foundation name still must be present and execute.
        artifact_filters = (
            "scoped_memory::",
            "installed_service_real_store_compiled_work_both_clock_signs",
            "calibrated_ask_loopback_all_provider_phases_and_uncertain_no_resend",
        ) if package == "coglet-hub" else ()
        selection = [arg for pattern in artifact_filters for arg in ("--skip", pattern)]
        all_names = inventory(run(package + ".list", base + ["--", "--list"]), required)
        excluded = {name for name in all_names if any(pattern in name for pattern in artifact_filters)}
        if required & excluded:
            raise ValueError("required foundation case cannot be excluded")
        names = all_names - excluded
        validate_run(run(package + ".test", base + ["--", "--test-threads=4", *selection]), names, len(excluded))
        counts[package] = len(names)
    native_name = "execution::private_store_tests::database::private_store_native_database_admission_readback_and_wal_provenance"
    native = run("private-store-database", ["cargo", "test", "--locked", "-p", "coglet-runtime",
                 "--features", "private-ownership-foundation,native-engine", "--lib", native_name,
                 "--", "--exact"])
    if (re.findall(r"^test (\S+) \.\.\. (\S+)$", native, re.MULTILINE) != [(native_name, "ok")]
            or not re.search(r"^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out;", native, re.MULTILINE)):
        raise ValueError("private store native database proof missing, skipped or failed"
                         + offenders(native, {native_name}))
    receiver_names = {
        "database_receiver::authenticated_database_manage_step_applied_receipt_retry_and_reopen",
        "database_receiver::authenticated_database_manage_step_absent_ticket",
        "database_receiver::authenticated_database_manage_step_marker_present_recovery_without_guest",
        "database_receiver::database_receiver_rejects_mismatched_approved_pins",
        "database_receiver::trusted_local_database_manage_step_applied_receipt_retry_and_reopen",
        "database_receiver::trusted_local_database_manage_step_absent_ticket",
        "database_receiver::trusted_local_database_marker_recovery_rejects_conflicts_before_wal_mutation",
    }
    receiver_names = {"device_lifecycle::" + name for name in receiver_names}
    receiver = run("database-receiver", ["cargo", "test", "--locked", "-p", "coglet-runtime",
        "--features", "private-ownership-foundation,native-engine", "--test", "device", "device_lifecycle::database_receiver",
        "--", "--test-threads=1"])
    outcomes = re.findall(r"^test (\S+) \.\.\. (\S+)$", receiver, re.MULTILINE)
    if (len(outcomes) != len(receiver_names) or {name for name, _ in outcomes} != receiver_names
            or any(status != "ok" for _, status in outcomes)
            or not re.search(rf"^test result: ok\. {len(receiver_names)} passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out;", receiver, re.MULTILINE)):
        raise ValueError("authenticated database receiver proof missing, skipped or failed"
                         + offenders(receiver, receiver_names))
    # Same declarative, language-neutral observation traces on the actual
    # encrypted receiver and independent finite mock. No filters or skip path.
    run("wire-build", ["cargo", "build", "--locked", "-p", "coglet-runtime",
                       "--features", "private-ownership-foundation", "--example", "private_observation_peer"])
    run("wire", ["python3", "scripts/ci/check_private_wire.py", "--evidence", str(evidence / "wire")])
    write_manifest(run, evidence, counts, deadline)


def excerpt(text, limit):
    """Keep both ends: the message starts a panic and ends a traceback."""
    text = text.strip()
    if len(text) <= limit:
        return text
    return text[:limit // 2] + "\n[...]\n" + text[-limit // 2:]


def read_tail(path, limit=1 << 20):
    try:
        with path.open("rb") as stream:
            stream.seek(max(0, path.stat().st_size - limit))
            return stream.read().decode("utf-8", "replace")
    except OSError:
        return ""


def failure_report(error, evidence):
    """Failed test names first, then why; progress() bounds the whole report."""
    lines = [f"foundation failed: {type(error).__name__}; see raw evidence"]
    step = getattr(error, "step", None)
    if step is None:
        lines.append(excerpt(str(error), 3000))
        return "\n".join(lines)
    stdout = read_tail(evidence / f"{step}.log")
    stderr = read_tail(evidence / f"{step}.stderr.log")
    lines.append(excerpt(f"step {step}: {error}", 600))
    lines += [f"FAILED {name}" for name in re.findall(r"^test (.+?) \.\.\. FAILED$", stdout, re.MULTILINE)]
    finished = set(re.findall(r"^test (\S+) \.\.\. \S", stdout, re.MULTILINE))
    started = re.findall(r"^test (\S+) (?:has been running for over \d+ seconds|\.\.\. )$",
                         stdout, re.MULTILINE)
    lines += [f"DID NOT FINISH {name}" for name in dict.fromkeys(started) if name not in finished]
    lines += re.findall(r"^wire case failed: .*$", stderr, re.MULTILINE)
    blocks = re.findall(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:$|\Z)",
                        stdout, re.MULTILINE | re.DOTALL)
    for name, block in blocks:
        panic = block.find("thread '")
        lines.append(f"---- {name} ----\n{excerpt(block[max(panic, 0):], 1000)}")
    if not blocks:
        # No libtest report: build, lint, crash, timeout or the wire script.
        cause = re.search(r"^(?:error(?:\[\w+\])?:|Traceback |thread '.*(?:panicked|overflowed))",
                          stderr, re.MULTILINE)
        lines.append(excerpt(stderr[cause.start() if cause else 0:] or stdout, 2000))
    return "\n".join(lines)


def cli():
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        # Python's default traceback writer can itself block forever on an
        # unread stderr pipe. Retain the traceback as evidence, never replay it.
        evidence = Path(os.environ.get("COGLET_PRIVATE_FOUNDATION_EVIDENCE", ROOT / "target/private-foundation"))
        try:
            evidence.mkdir(parents=True, exist_ok=True)
            (evidence / "checker.failure.log").write_text(traceback.format_exc())
        except OSError:
            pass  # Storage failure still exits nonzero, never qualifies success.
        try:
            report = failure_report(error, evidence)
        except Exception:  # Reporting must never change the exit status.
            report = f"foundation failed: {type(error).__name__}; see raw evidence"
        progress(report)
        return 130 if isinstance(error, KeyboardInterrupt) else 1
    return 0


if __name__ == "__main__":
    raise SystemExit(cli())