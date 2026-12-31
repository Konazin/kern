# Kern prompt V2: controlled experiment

The goal is **task correctness first**, with an economical context and healthy tool behavior.
A/B/C/D is a 2×2 experiment: each treatment can be measured individually and together.

| Profile | System prompt | Tool descriptions |
| --- | --- | --- |
| A (control) | Existing prompt | Existing descriptions |
| B | V2 | Existing descriptions |
| C | Existing prompt | V2 descriptions |
| D | V2 | V2 descriptions |

The default remains A. The V2 prompt is inspired by the separation of responsibilities in
OpenCode, not a copy of its prompt. It separates the agent's role, harness interaction,
codebase workflow, verification, communication, and contextual project instructions.
V2 tool descriptions explain when to use each existing tool: in particular, targeted
edits versus whole-file creation/replacement. Names, arguments, permissions, risk
classification, execution, and verification machinery are unchanged.

The experiment is exposed only on `kern run`, not the TUI. `--prompt-profile` conflicts
with `--prompt`; omission uses the existing behavior.

## Four independent tasks

- **targeted-fee:** identify and fix one incorrect amount in a long existing Python file.
  The grader requires that unrelated lines remain byte-for-byte unchanged.
- **independent-defects:** repair two separate bugs; visible and independent tests check
  boundary cases and preservation of the existing test files.
- **reservation-cancel:** implement a feature and write a meaningful test. The independent
  grader checks functionality and verifies the new tests reject a no-op mutant.
- **read-only-retry:** trace a policy across files and explain the result without changing
  files or using write/execution tools. The simple answer rubric checks required evidence
  terms, not general semantic quality; the full answer is saved for human review.

Each profile receives the identical task and fixture for a given case. Run order is
shuffled within each case/repetition using a fixed schedule seed. There is no hidden
grader in the project or model context. Each trial starts with a fresh project and
isolated Kern configuration/home. Grading executes the generated code independently
inside a read-only offline bubblewrap sandbox.

## Run on Linux

Requirements: Rust, Python 3, bubblewrap with user namespaces, and a running local
llama-server (the existing Dory server at port 8131 works with the runner interface).
Keep server quantization, template, context length, sampling, reasoning configuration,
and other workloads fixed across the profiles.

From the experiment branch:

```bash
cargo build --release --locked
python3 bench/prompt_v2.py --check
```

Smoke test (4 trials):

```bash
python3 bench/prompt_v2.py --label dory-smoke --model-label "Dory 2.0 4B Q8_K_XL Vulkan ctx=32768 temp=1 top_p=.95" --case targeted-fee --repetitions 1 --timeout 1200
```

Complete single pass (16 trials):

```bash
python3 bench/prompt_v2.py --label dory-full --model-label "Dory 2.0 4B Q8_K_XL Vulkan ctx=32768 temp=1 top_p=.95" --repetitions 1 --timeout 1200
```

Repeat with a fresh label and `--repetitions 3` for 48 trials. The timeout is
per trial, in seconds. The runner defaults to thinking medium and max output 8192;
both can be explicitly changed for the whole batch with `--thinking` and
`--max-output`. The schedule seed is **not** the inference sampling seed.
Repeat the identical command with `--resume` to continue an interrupted batch.
A manifest records the binary/suite hashes, server metadata, selected configuration,
and schedule. Record the exact server launch/config in `--model-label` as well.

## Evidence and metrics

Each attempt writes the actual input, complete request/tool/response trace, model
answer, stderr, file snapshots/diff, Kern report, and external grader result under
`bench/results/prompt-v2/<label>/`. A JSONL trace is opt-in, refuses overwrites, and is
created with mode 0600 on Unix. **It contains raw project/model data; do not publish
it unreviewed.** It records the harness/backend interface rather than raw HTTP/SSE;
the server's own prompt template and inference internals are not independently traced.

Recorded metrics include:

- initial system prompt and tool-schema character counts, first context/prompt tokens,
  total reported prompt/completion tokens, LLM calls and elapsed time;
- advertised tools, structured calls and arguments, executed tool events and statuses,
  invalid arguments, unknown names, exact repeated calls, whole-file writes on existing
  or previously written paths, writes per path, time to first tool and first successful
  edit tool, verification outcomes, compactions, cut-off responses and classifier calls;
- full answer, independent hidden/visible tests, preservation, and completion status.

`correct` means the independent result is valid; `passed` also requires a successful
finished Kern run. A correct file generated in a timed-out run is not a pass.
To diagnose the repeated-write hypothesis, inspect the advertised tools in the first
request, structured calls in each response, then actual tool start/end events and
the next request's tool result. A repeated write attempt is not necessarily a
successful rewrite; the diff and tool status are separate evidence.

Compare B−A, C−A, D−B and D−C before selecting D. Prefer correctness and completion
over minimizing tokens; compare time and tool behavior only among comparable tasks.
These four synthetic tasks and three repetitions are a diagnostic, not a general
coding benchmark or statistical proof. No claim of model performance is made until
the live trials actually run.

The `--check` mode needs no model: it validates correct reference fixtures, negative
controls and the trace metric fixture. It is not a Rust build or inference test.
