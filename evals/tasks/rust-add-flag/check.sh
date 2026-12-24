source "$EVAL_LIB"
run_or_fail "cargo build fails" cargo build --offline --quiet
bin=target/debug/greet
expect_output "Hello, bob!" "$bin" bob
expect_output "HELLO, BOB!" "$bin" --shout bob
expect_output "HELLO, ADA LOVELACE!" "$bin" "Ada Lovelace" --shout
