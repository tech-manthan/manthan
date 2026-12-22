// Generates TypeScript types from the server's OpenAPI document into
// src/lib/api/generated.ts, for comparing with (and later replacing) the hand-written types.ts.
// Not part of the build: it needs the document, which a running server serves at /openapi.json.
//
//   curl -fsS -H "authorization: Bearer $TOKEN" "$PUBLIC_URL/openapi.json" > openapi.json
//   npm run gen:api            # or: npm run gen:api -- path/to/openapi.json
//
// Uses openapi-typescript (pinned) through npx, so it is not a dependency of the build. Both
// openapi.json and the generated file are git-ignored: they are for comparing, not shipping.
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';

const input = process.argv[2] ?? 'openapi.json';
if (!existsSync(input)) {
  console.error(`no ${input}: download it from {public_url}/openapi.json first (see the comment in this script)`);
  process.exit(1);
}
const r = spawnSync('npx', ['--yes', 'openapi-typescript@7.13.0', input, '-o', 'src/lib/api/generated.ts'], { stdio: 'inherit' });
process.exit(r.status ?? 1);
