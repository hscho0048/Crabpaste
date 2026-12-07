# Drag-and-Drop File Transfer Root Cause Report

Date: 2026-07-03 · Tree state: uncommitted working tree at `C:\Users\choho\Crabpaste` (55/55 core tests passing, `cargo check --workspace` clean, clippy `-D warnings` clean on core)

> Supersedes the 21:54 revision of this report, which described RC-1 as unfixed. RC-1 has since been implemented and tested in this working tree; this revision documents that fix and adds a second confirmed root cause (RC-2) found by re-tracing the flow against the current code.

## 1. Executive Summary

**Two root causes identified. One is confirmed and already fixed in the current working tree; the second is confirmed by code inspection and is the top remaining cause of real-world failures.**

- **RC-1 (CONFIRMED, FIXED in this tree):** the sender silently cancelled the drag when the local left-mouse-up arrived before the asynchronous Explorer selection query finished. The wrong transition was `SelectionQueryInFlight + LocalLeftMouseUp(peer)` → `Cleared`. It is now `→ FinishPending(peer)` → send after the query resolves, implemented via `FileDragState.gesture_id` + `finish_requested_peer_id` in `crates/crabpaste-core/src/agent/file_drag.rs`, covered by 6 regression tests (all passing). Cold PowerShell COM (1–3 s on first call) made this race near-deterministic on fresh app starts.
> **Update (same day, later session):** RC-2 and the visibility gaps below have now been implemented exactly per §7 (`recent_drop_grants` grace window + failed-activity recording), with 6 additional tests (61/61 passing). §7/§8 remain as the implementation record.

- **RC-2 (CONFIRMED by inspection — now FIXED per §7):** the RC-1 fix *widens* an existing receiver-side race: `FileTransferStart` can now legitimately arrive **seconds after** the drop (while the selection query resolves). If the sender's user has meanwhile dragged the cursor back across the boundary, the receiver has already removed the sender from `incoming_control_boundaries` (`finish_boundary_return`, control_handoff.rs:474–498), so `file_transfer_receive_block_reason` (transfer.rs:323–347) rejects the Start with `no_active_control_handoff` — **silently** (transfer.rs:145 is a `tracing::debug`, no activity entry). Subsequent chunks and Complete are also dropped silently (transfer.rs:224, :278 — unknown `transfer_id` → `Ok(())`). Meanwhile the **sender records Started → Completed** (its send queue accepted everything). Net user experience: *UI says "Done", no file ever appears* — exactly the reported symptom.
- A third, smaller defect (visibility): an **empty/failed Explorer selection** on the sender ends the gesture with only a `tracing::debug` (file_drag.rs:164–183) — no transfer-activity entry — so a shell-side selection failure is indistinguishable from "nothing happened."

## 2. Skills Used

- **superpowers:systematic-debugging** — traced the 17-step flow transition-by-transition against the current code; confirmed RC-1's wrong transition is gone and identified RC-2 as the first *remaining* wrong transition (boundary removed before delayed `FileTransferStart`).
- **Context Mode** — `git status`/`rg -n` symbol maps only; read four targeted code slices (file_drag.rs, transfer.rs gate, finish_boundary_return, input_control left-up path); never dumped whole files.
- **Code Review Graph** — full sender→receiver impact graph (§4/§5) with per-step file/function/failure-point/test-coverage.
- **Ponytail** — fix plan is two small, single-transition changes plus two visibility lines; no architecture change; no duplicate validation path.
- **Rust/Tauri Safety Review** — verified Tauri contracts untouched, PowerShell runs hidden (`CREATE_NO_WINDOW` + `-WindowStyle Hidden`), path sanitization (`safe_relative_file_name`) intact, no input-hot-path blocking (queries `spawn_blocking`, sends spawned).
- **Low-RAM Performance Audit** — chunk cap enforced *before* base64 decode (`MAX_ENCODED_CHUNK_LEN`, transfer.rs ~213), 64 KiB chunks, 512-message bounded peer queue gives sender backpressure, temp cleanup on disconnect/failure verified by tests.
- **Test Debt Triage** — `cargo test -p crabpaste-core`: **55 passed / 0 failed** (no pre-existing failures); check + clippy clean.

## 3. Reproduction Assumptions

Two Windows PCs (A = sender, B = receiver), paired, mouse sharing enabled both sides, screen layout boundary from A to B, A's mouse controlling B at drop time. **Cannot be reproduced on this single machine:** real OLE drag with Explorer foreground, injected left-up on B, cross-machine message ordering under human timing. What *is* reproduced locally: every state transition via unit tests (both RC-1's fixed behavior and RC-2's rejection are exercised in-process; RC-2's rejection is pinned by `file_transfer_start_without_control_handoff_is_ignored`).

The highest-probability real-world failure sequence (RC-2): user drags a file across the boundary on a **freshly started app** (cold COM → selection query takes 1–3 s), drops on B, and immediately flicks the mouse back toward A. The boundary returns before the query resolves → the delayed Start is rejected → sender UI shows "Done", nothing arrives.

## 4. Current Drag/Drop State Machine

Sender `FileDragState` (agent/mod.rs:100–115): `left_button_down`, `drag_distance_px`, `query_in_flight`, `gesture_id`, `target_peer_id`, `finish_requested_peer_id`, `files`.

1. **Idle** —(local left-down; input_control.rs ~327 → `start_file_drag_gesture` file_drag.rs:56)→ **Dragging** (`gesture_id += 1`, fields reset)
2. **Dragging** —(local moves → `track_file_drag_motion` :82, cumulative ≥ 8 px)→ **DragArmed** (`file_drag_ready_for_candidate` :236)
3. **DragArmed** —(boundary cross → `capture_file_drag_candidate` :107 → `begin_file_drag_candidate` :95)→ **SelectionQueryInFlight** (`query_in_flight=true`, `target_peer_id` **latched synchronously**, gesture id captured; PowerShell selection query spawned; then control handoff to peer)
4. **SelectionQueryInFlight** —(query resolves first → `complete_file_drag_candidate` :134; gesture id matches; files non-empty; no pending finish)→ **FilesReady** (files parked)
5. **FilesReady** —(left-up, forwarded to peer; input_control.rs:446–449 → `finish_file_drag_gesture` :191)→ **Sending** (files taken under lock, sent after unlock; `spawn_file_drag_send` → `send_file_transfer_to_peer` transfer.rs:36 — activity Started, `FileTransferStart`, 64 KiB chunks, Complete)
6. **SelectionQueryInFlight** —(left-up first)→ **FinishPending(peer)** (`finish_requested_peer_id=Some`, state *not* cleared) —(query resolves, id matches, files non-empty)→ **Sending** *(this is the RC-1 fix)*
7. **FinishPending/SelectionQueryInFlight** —(empty selection or query error)→ **Idle** (cleared; currently `tracing::debug` only — visibility gap)
8. Stale results (`gesture_id` mismatch after a new drag) are discarded (`complete_file_drag_candidate` early return).

Receiver: injected left-up → `capture_incoming_file_drop_destination` (file_drag.rs:6; requires active boundary; Win32 cursor/window sample synchronous, COM folder resolution detached, 5 s TTL) → `handle_file_transfer_start` (transfer.rs:129; **gate** `file_transfer_receive_block_reason` :323) → `prepare_incoming_transfer` (file_transfer.rs:66; path sanitization, count/size caps, `.part` temps) → `append_chunk` (:143; offset/size checks) → `finish_transfer` (:169; sorted commit with rollback) → activity entry.

## 5. Evidence

| Step / concern | File → function | Finding |
|---|---|---|
| Left-down/up captured while controlling peer | `agent/input_control.rs` ~327, 446–449 | Left-up **is** captured and forwarded, and `finish_file_drag_gesture` runs on the sender (H4 disproved). Recovery-cooldown/pause paths clear the gesture early — documented edge, not the reported bug. |
| Selection query timing | `agent/file_drag.rs:95–132` | Target latched synchronously; query spawned off the hot path. RC-1 previously lost the race (original code cleared on mouse-up; a later 1.5 s poll hack still lost on cold COM). Now FinishPending. Tests: `file_drag_finish_waits_for_slow_selection_query`, `file_drag_latches_target_before_selection_query_finishes`, `late_selection_result_after_new_drag_is_ignored` — all pass. |
| Empty selection | `agent/file_drag.rs:164–183` | `Ok(empty)`/`Err` arms clear pending finish and log **debug only** — no activity entry (H1 possible in shell edge cases; currently invisible in UI → H9 gap). |
| Receiver gate | `agent/transfer.rs:323–347` | Requires `incoming_control_boundaries.contains_key(sender)` at the instant Start arrives. Correct as a security gate; has no memory of a just-completed drop. |
| Boundary removal | `agent/control_handoff.rs:474–498` (`finish_boundary_return`, called from `maybe_return_control_at_boundary` :431) | The cursor returning home removes the sender's boundary **immediately** — no grace period for an in-flight drop (H5 → RC-2). |
| Silent rejection | `agent/transfer.rs:145` (Start), `:224` (unknown-id chunk), `:278` (unknown-id complete) | All return `Ok(())` with at most a debug log; **no receiver activity entry**. |
| Sender false "Completed" | `agent/transfer.rs:36–70` | `send_to_peer` success = queued locally, not delivered/accepted; a rejected transfer still records Started→Completed on the sender. |
| Drop destination | `shell_drop.rs:41–75` | Win32 sampled at event time (earlier race already fixed); COM resolution detached with 5 s TTL; Desktop resolved natively in Rust; fallback `Downloads\Crabpaste` (H6 = graceful degradation, not a failure). |
| Chunk safety / memory | `agent/transfer.rs` ~213, `file_transfer.rs:143` | Encoded-size cap before decode; per-chunk and remaining-size caps; bounded 512-message peer queue; temp cleanup on disconnect (`unregister_connection_removes_pending_file_transfer_temps` passes). H7/H8 covered by tests incl. `failed_second_rename_rolls_back_committed_files`, `zero_byte_file_finishes_as_empty_file`. |

Hypothesis verdicts: **H2 = RC-1 (confirmed, fixed)** · **H5 = RC-2 (confirmed by inspection, unfixed, top remaining)** · **H9 partially true** (silent empty-selection + silent receiver rejection + sender false-Completed) · **H6** works-as-designed fallback · **H1** possible in shell edge cases, now bounded and log-diagnosable · **H3, H4, H7, H8** disproved by code inspection plus passing tests.

## 6. Root Cause

**First wrong transition (historical, fixed in this tree):** sender, `finish_file_drag_gesture` (agent/file_drag.rs):
`SelectionQueryInFlight + LocalLeftMouseUp(peer)` → `Cleared` — no `FileTransferStart` ever emitted, receiver never involved, UI empty. Fixed to `→ FinishPending(peer)` with gesture-generation guarding.

**First wrong transition remaining (ranked #1, high confidence):** receiver, when the sender's cursor returns home while a drop's Start is still in flight:
`DropOccurred(peer) + BoundaryReturned(peer)` → boundary removed (`finish_boundary_return`) → subsequent `FileTransferStart(peer)` → **rejected `no_active_control_handoff`, silently**. The receiver already *knows* a drop just occurred (it ran `capture_incoming_file_drop_destination` on the injected left-up, gated on the then-active boundary) but discards that knowledge for gating purposes.

**Ranked #2 (visibility, high confidence, trivial):** the four silent failure paths above make every remaining failure mode invisible; the sender additionally reports success on queue-accept.

## 7. Exact Fix Plan

**Change 1 — receiver drop-grace window (fixes RC-2 without weakening the unsolicited-transfer gate).**
- Files: `crates/crabpaste-core/src/agent/mod.rs`, `crates/crabpaste-core/src/agent/file_drag.rs`, `crates/crabpaste-core/src/agent/transfer.rs`
- Functions:
  - `InnerState` (mod.rs ~66–92): add `recent_drop_grants: Mutex<HashMap<String, u64>>` (peer_id → expires_at_ms).
  - `capture_incoming_file_drop_destination` (file_drag.rs:6): immediately after the existing boundary check passes (i.e., only on an injected left-up during a *verified active handoff*), synchronously insert `recent_drop_grants[peer] = now_epoch_ms() + FILE_DROP_DESTINATION_TTL_MS`.
  - `file_transfer_receive_block_reason` (transfer.rs:323): change the final gate from "boundary present" to "boundary present **or** unexpired grant for `peer_id`" (consume/refresh policy: leave the grant in place until TTL; purge expired entries on read).
  - Purge the peer's grant in `unregister_connection` (mod.rs:893), `remove_peer` (mod.rs ~3009-area cleanup block), and `handle_control_cancel` (control_handoff.rs:269).
- Current problem: a legitimate drop's `FileTransferStart` loses the race against boundary return, and FinishPending (RC-1 fix) makes that window seconds wide on cold COM.
- Why minimal: reuses the existing verified drop signal (injected left-up + then-active boundary) and the existing `FILE_DROP_DESTINATION_TTL_MS = 5_000` constant; a peer that never dropped during an active handoff still cannot start a transfer — **not** an unsolicited-transfer relaxation.
- Risk: MEDIUM (receiver gate logic; must land with the tests in §8).

**Change 2 — make failures visible (fixes ranked #2).**
- File: `crates/crabpaste-core/src/agent/transfer.rs`, `handle_file_transfer_start` (:129–147): when `file_transfer_receive_block_reason` returns `Some(reason)`, call `record_transfer_activity(Incoming, peer, transfer.files.len(), total_bytes, Failed, Some(reason))` before returning `Ok(())`.
- File: `crates/crabpaste-core/src/agent/file_drag.rs`, `complete_file_drag_candidate` (:160–183): in the `Ok(empty)` and `Err` arms **when `finish_matches`**, call `record_transfer_activity(Outgoing, peer, 0, 0, Failed, Some("explorer selection empty" / error text))`.
- Current problem: silent no-ops; sender shows a false "Done".
- Why minimal: two call sites, existing helper, no protocol change. (Fully fixing sender false-"Completed" on receiver rejection requires a transfer-ack protocol message — deliberately out of scope; listed in §11.)
- Risk: LOW.

## 8. Tests To Add

| Test | File | Behavior covered | Before fix | After fix |
|---|---|---|---|---|
| `transfer_start_accepted_within_drop_grace_after_boundary_return` | `crates/crabpaste-core/src/agent/tests.rs` | Boundary set → grant recorded (simulate injected left-up path) → boundary removed (return) → `handle_file_transfer_start` **accepted** | FAILS (rejected) | passes |
| `transfer_start_rejected_after_drop_grace_expires` | same | Grant with expired timestamp → Start rejected | passes (security pin) | passes |
| `transfer_start_rejected_without_any_drop_grant` | same | No boundary, no grant → rejected (complements existing `file_transfer_start_without_control_handoff_is_ignored`) | passes (security pin) | passes |
| `rejected_transfer_start_records_failed_activity` | same | Change 2, receiver visibility | FAILS (no entry) | passes |
| `empty_selection_with_pending_finish_records_failed_activity` | same | Change 2, sender visibility | FAILS (no entry) | passes |

Existing RC-1 regression tests (already in tree, all passing — do not weaken): `file_drag_finish_waits_for_slow_selection_query`, `file_drag_latches_target_before_selection_query_finishes`, `late_selection_result_after_new_drag_is_ignored`, `file_drag_empty_selection_clears_pending_finish_without_transfer`, `file_transfer_start_after_mouse_up_still_requires_active_handoff`, `sender_records_activity_when_drag_transfer_starts`.

## 9. Verification Commands

```powershell
cargo fmt --all
cargo test -p crabpaste-core
cargo check --workspace
cargo clippy -p crabpaste-core --all-targets -- -D warnings
cargo clippy -p crabpaste-cli --all-targets -- -D warnings
cargo clippy -p crabpaste-tauri --all-targets -- -D warnings
cargo tauri build --target x86_64-pc-windows-msvc --no-bundle
cargo tauri build --target aarch64-pc-windows-msvc --no-bundle
```

Status at report time: fmt / test (55/55) / check / clippy(core) verified clean on the current tree; both no-bundle exes last built successfully from this tree (x64 22:10, ARM64 22:15). Note: a stale `crabpaste-tauri.exe` can hold a lock on the release exe — `Get-Process crabpaste-tauri -ErrorAction SilentlyContinue`, stop only the Crabpaste process, rebuild.

## 10. Manual Two-PC Checklist

1. Stop stale `crabpaste-tauri.exe` on both PCs.
2. Start the new exe on both PCs.
3. Pair A and B.
4. Open Explorer on A and select one small txt file.
5. Drag from A Explorer to B Desktop.
6. Verify file appears on B Desktop.
7. Drag from A Explorer to an open B Explorer folder.
8. Verify file appears in that folder.
9. Drag a zero-byte file.
10. Drag multiple files.
11. Disconnect mid-transfer and verify no `.part` files remain.
12. Check transfer activity UI for success/failure detail.
13. **RC-1 confirmation:** repeat step 5 immediately after app start (cold COM) and release the mouse the instant it crosses the boundary — the transfer must still start seconds later.
14. **RC-2 confirmation:** drop on B, then *immediately* flick A's mouse back across the boundary. Until Change 1 is implemented this is expected to FAIL (sender shows "Done", no file arrives, receiver logs `ignored file transfer start`) — observing that confirms RC-2 on hardware.

## 11. Remaining Risks

- Explorer/Desktop selection can still return empty in shell edge cases (virtual folders, non-filesystem items, multi-window selection quirks) — Change 2 makes this diagnosable, not preventable.
- Receiver drop-destination COM resolution can lose its 5 s race → files land in `Downloads\Crabpaste` (by-design fallback, not a failure).
- Sender "Completed" is queue-level, not delivery-level; true end-to-end confirmation needs a transfer-ack protocol message (wire change — deliberately out of scope here).
- PowerShell COM remains slower than native OLE drag-data access; FinishPending tolerates but does not remove the latency.
- Directories are intentionally unsupported (only `is_file()` entries are enqueued).
- RC-2's fix (Change 1) and the visibility fix (Change 2) are now **implemented and unit-tested**; checklist step 14 is the confirming hardware experiment (expected to PASS after this fix).
