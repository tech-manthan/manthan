source "$EVAL_LIB"
py_test
python3 -B -I -c 'import sys; sys.path.insert(0, "."); from temp import c_to_k, f_to_c; assert abs(c_to_k(0) - 273.15) < 1e-9 and abs(f_to_c(50) - 10) < 1e-9' || fail "c_to_k or f_to_c is wrong"
grep -q 'c_to_k' tests/test_temp.py || fail "no test for c_to_k"
grep -q 'test_f_to_c' tests/test_temp.py || fail "the existing test of f_to_c was removed"
