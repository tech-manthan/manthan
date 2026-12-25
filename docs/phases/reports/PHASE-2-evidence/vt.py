"""Minimal terminal replay: applies cursor moves and text from a raw pty log to a grid and
prints the screen each time an approval box (' Allow ') first appears, plus the final screen."""
import re, sys
ROWS, COLS = 45, 120
data = open(sys.argv[1], 'rb').read().decode('utf-8', 'replace')
grid = [[' '] * COLS for _ in range(ROWS)]
r = c = 0
tok = re.compile(r'\x1b\[([0-9;?]*)([ -/]*)([@-~])|\x1b[()][0-9A-Za-z]|\x1b[=>78]|\x1b\][^\x07]*\x07|([\r\n\b])|([^\x1b\r\n\b]+)')
def screen():
    return '\n'.join(''.join(row).rstrip() for row in grid).rstrip()
shots, last_has, pending = [], False, ''
for m in tok.finditer(data):
    params, _, final, ctl, text = m.group(1), m.group(2), m.group(3), m.group(4), m.group(5)
    if final:
        ps = [int(p) if p.isdigit() else 0 for p in (params or '').replace('?', '').split(';')]
        if final == 'H':
            r = max(ps[0] if ps and ps[0] else 1, 1) - 1
            c = max(ps[1] if len(ps) > 1 and ps[1] else 1, 1) - 1
        elif final == 'J' and not (params or '').startswith('?'):
            if ps[0] == 2 or ps[0] == 3:
                grid = [[' '] * COLS for _ in range(ROWS)]
        elif final == 'K':
            for x in range(c, COLS): grid[r][x] = ' '
        elif final == 'C': c += ps[0] or 1
        elif final == 'G': c = (ps[0] or 1) - 1
    elif ctl:
        if ctl == '\r': c = 0
        elif ctl == '\n': r = min(r + 1, ROWS - 1)
        elif ctl == '\b': c = max(c - 1, 0)
    elif text:
        for ch in text:
            if 0 <= r < ROWS and 0 <= c < COLS: grid[r][c] = ch
            c += 1
        s = screen()
        has = ' Allow ' in s and '[n]' in s
        if has:
            pending = s
        elif last_has:
            shots.append(pending)
        last_has = has
for i, s in enumerate(shots, 1):
    print(f'--- screen when approval {i} was shown ---\n{s}\n')
print('--- final screen ---\n' + screen())
