source "$EVAL_LIB"
expect_output "Hello, ada!" python3 -B greet.py ada
expect_output "$(printf 'Hello, ada!\nHello, ada!\nHello, ada!')" python3 -B greet.py --count 3 ada
expect_output "$(printf 'Hello, bo!\nHello, bo!')" python3 -B greet.py bo --count 2
