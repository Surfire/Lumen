# Windows Personal Agent acceptance for #133

This covers the four interaction changes from PR #133 and the follow-up review.
Run the native checks on Windows 11 with the built application and a dedicated test profile.
Use harmless files, an isolated conversation and a local provider whose incoming request can be inspected.

## Design and review

- The Agent WebView owns composition, mention selection and in-memory drafts. The native bridge restricts Agent RPC to the bundled Agent page and launcher handoffs to the launcher. WebView2 file objects supply drop paths. The JSON message supplies only a draft identifier.
- The existing search worker keeps the latest mention separately from launcher work. Name lookup returns at most six indexed hits. It filters known placeholders and protected paths without statting each suggestion. Parent labels must also work when an unrelated non-ASCII directory crosses the byte offset of the home prefix.
- The host checks file availability on drop and again before sending, since files can change. It uses the regular drag validator, Windows drive type and preview metadata checks plus shared Agent policy. Deleted, unsupported or evicted attachments block the turn before provider dispatch. Removing a chip drops its path from the outgoing attachment list. Generated launcher prompts include basenames only.
- Each WebView start carries a request ID through the native callback and every early error. The UI binds pending turns by that ID. Launcher and Quick Agent events have no WebView request ID.
- The shared core refreshes the current selection on a retry, keeping one unanswered message row. First-turn excerpts and PDF OCR results require an indexed document stamp that matches live file metadata.
- Warm and cold window initialization consume the handoff once. Composition takes priority over selection, submission and inline rename. Late mention or drop replies cannot attach an earlier draft's files to a new conversation. Session drafts stay in WebView memory only. Closing or discarding the WebView may remove unsent text.

## Static and automated checks

Run from the repository root with the locked Windows workspace.

```sh
cargo fmt --manifest-path windows/Cargo.toml --check
cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path windows/Cargo.toml --locked
node --test windows/ui/tests/*.test.mjs
python3 -B scripts/check-i18n.py
```

The Rust tests include a real temporary index, a deleted attachment and forged JSON drop paths.
The Windows-only offline-attribute case requires a native test run.
The Node tests exercise the production Agent script with simulated DOM and host events.

## Windows 11 desktop sign-off

Record the build, WebView2 runtime, keyboard layout, DPI, locale and observations with the run.
The following checks remain pending until performed on the target desktop.

- [ ] Cold launch via multi-select → Ask AI. Reopen with another selection while warm. Check for one draft, no stale path, unique removable chips and no provider traffic until Send. Check Summarize starts once, with only the intended files.
- [ ] Leave a prompt and attachment in an existing session. Hide the window, choose different files in the launcher, and use Ask AI. Send from the new draft and verify only the new selection reached the provider. Return to the old session to recover its draft.
- [ ] Submit two new drafts quickly, each with different attachments. Delay or fail one request. Verify the active conversation, retry payload and next turn retain only that conversation's selection. Retry the same unanswered prompt after replacing the attachment, then inspect the outgoing request and reloaded session.
- [ ] Replace indexed text and PDF files with redacted versions while indexing is paused. Confirm neither the first request nor an OCR lookup on page 2 contains the old text. Restore indexing after the check.
- [ ] Type `@报告` with Microsoft Pinyin. Composing, confirming a candidate, holding Enter through commit, or closing the IME must neither submit nor attach. A fresh Enter sends once. Shift+Enter inserts a newline. Repeat in the rename input.
- [ ] Check ArrowUp/Down, Escape, Enter, Tab, mouse choice, caret movement and rapid edits with similar names in different directories and at least seven hits. Select the last suggestion at a small window size. A stale reply must not reopen the menu or insert a different file.
- [ ] Drag resident files from Explorer, including duplicates and a folder. Remove one chip, send, and inspect the provider request for the exact remaining paths. Test 32 and 33 files. Reject UNC paths, mapped network drives, symlinks, junctions, private Agent files and unreadable files.
- [ ] Drag an online-only OneDrive file alongside a resident file. Verify the skipped-file notice, unchanged online-only attributes and zero materialization via the sync client and file I/O tracing. Evict or delete an accepted attachment before Send. Verify no provider request and an editable draft, then remove the unavailable file and resend.
- [ ] Switch conversations and start a new one during a drop, during a lookup, and when a background approval appears. Check that an existing session recovers its draft and no new session receives another session's files. Retry a failed turn and inspect its own attachment list.
- [ ] Choose a folder and a skill for an unsent draft. Switch to a session with no workspace and verify the outgoing request uses neither choice. Switch back and verify both choices return. Retry a failed turn after choosing a new folder and check that only the retry uses the original folder.
- [ ] Send an unavailable attachment from an existing conversation and switch away before the rejection arrives. On return, check that the rejected draft is editable. Repeat after starting a replacement draft and confirm it survives the late rejection.
- [ ] Scroll up during streaming, stay at the chosen position, then use Jump to bottom. Verify the capsule hides at the end, including on an empty thread.
- [ ] Rename with the pencil, confirm with Enter or OK, cancel with Escape and restart to verify persistence. Check title, chip and button labels in the eight supported locales, at normal and high DPI, with keyboard and Narrator.
