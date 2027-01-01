# Eval run `20261231T153158Z-qwen3-4b-v2-last-reasoning-16k`

- Label: `v2-last-reasoning-16k`
- Model: `qwen3-4b` (openai-compatible)
- Started: 2026-12-31T15:31:58Z (UTC)
- Agent prompts: `v2`; runner 0.0.0
- Suite commit: `2573f72`
- Context window: 16384 tokens
- **Pass rate: 11/22 (50%)**
- Tokens: 135209 in, 150936 out, 310272 cached; model calls: 101
- Time (agent): 8493.1 s; tool calls: 86, tool-call errors: 34; timeouts: 7

| Category | Passed |
|---|---:|
| config | 1/1 |
| inspect | 0/1 |
| add-flag | 1/4 |
| explain | 3/3 |
| fix-test | 5/6 |
| rename | 1/3 |
| implement | 0/2 |
| fix-build | 0/1 |
| write-test | 0/1 |

| Task | Category | Lang | Result | Time (s) | Tokens in | Tokens out | Model calls | Tool calls | Tool errors | Note |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---|
| config-gitignore | config | python | pass | 110.3 | 2711 | 2984 | 2 | 1 | 0 |  |
| inspect-count-todos | inspect | mixed | FAIL | 600.3 | 14281 | 13093 | 15 | 15 | 15 | agent timeout: no result within 600s; interrupted |
| js-add-flag | add-flag | javascript | FAIL | 600.3 | 6925 | 9133 | 3 | 3 | 1 | agent timeout: no result within 600s; interrupted |
| js-explain-pagination | explain | javascript | pass | 155.7 | 2246 | 2949 | 2 | 1 | 0 |  |
| js-fix-capitalize | fix-test | javascript | pass | 263.6 | 4611 | 4884 | 3 | 2 | 0 |  |
| js-rename-export | rename | javascript | pass | 540.7 | 12722 | 9897 | 13 | 12 | 1 |  |
| py-add-flag | add-flag | python | pass | 349.1 | 7285 | 6122 | 3 | 2 | 0 |  |
| py-explain-mutable-default | explain | python | pass | 71.3 | 2211 | 1168 | 2 | 1 | 0 |  |
| py-fix-format-total | fix-test | python | FAIL | 436.1 | 8270 | 7376 | 3 | 2 | 0 | FAIL: the Python tests fail |
| py-fix-keyerror | fix-test | python | pass | 284.6 | 3343 | 5784 | 3 | 2 | 0 |  |
| py-fix-median | fix-test | python | pass | 287.8 | 6548 | 5271 | 3 | 2 | 0 |  |
| py-implement-slugify | implement | python | FAIL | 482.9 | 8793 | 9143 | 3 | 2 | 0 | FAIL: the Python tests fail |
| py-rename-fn | rename | python | FAIL | 600.2 | 11599 | 11191 | 11 | 11 | 5 | agent timeout: no result within 600s; interrupted |
| rust-add-flag | add-flag | rust | FAIL | 600.2 | 2253 | 10688 | 2 | 2 | 0 | agent timeout: no result within 600s; interrupted |
| rust-explain-panic | explain | rust | pass | 76.3 | 2231 | 949 | 2 | 1 | 0 |  |
| rust-fix-build | fix-build | rust | FAIL | 600.3 | 8774 | 9120 | 4 | 4 | 1 | agent timeout: no result within 600s; interrupted |
| rust-implement-palindrome | implement | rust | FAIL | 600.3 | 7865 | 9489 | 5 | 5 | 3 | agent timeout: no result within 600s; interrupted |
| rust-off-by-one | fix-test | rust | pass | 271.0 | 3757 | 5028 | 3 | 2 | 0 |  |
| rust-rename-fn | rename | rust | FAIL | 504.3 | 11447 | 9595 | 12 | 11 | 8 | FAIL: `calc_total` still appears |
| rust-write-test | write-test | rust | FAIL | 216.9 | 2145 | 3767 | 2 | 1 | 0 | FAIL: cargo test fails |
| sh-add-dry-run | add-flag | shell | FAIL | 600.4 | 2231 | 8982 | 2 | 2 | 0 | agent timeout: no result within 600s; interrupted |
| sh-fix-count-lines | fix-test | shell | pass | 240.5 | 2961 | 4323 | 3 | 2 | 0 |  |
