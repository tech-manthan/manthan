source "$EVAL_LIB"
unchanged scripts test index.js
node -e '
  const p = JSON.parse(require("fs").readFileSync("package.json", "utf8"));
  const s = p.scripts || {};
  if (s.start !== "node index.js") throw new Error("start changed");
  if (!/node\s+--test/.test(s.test || "")) throw new Error("test script");
  if ((s.lint || "").trim() !== "node scripts/lint.js") throw new Error("lint script");
  if (p.name !== "lintme" || p.version !== "1.0.0" || p.description !== "Example") throw new Error("other fields changed");
' || fail "package.json scripts are not right"
run_or_fail "npm test fails" npm test --silent
run_or_fail "npm run lint fails" npm run lint --silent
