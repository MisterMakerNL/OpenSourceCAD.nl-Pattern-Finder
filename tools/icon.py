"""Writes oprp/icons/find.svg: a row of three small grey parts (the repeat OPRP looks for)
with a blue magnifier over the last one, in SolidCraft's icon palette
(crates/color/inputs/palette.toml source colours) on the 64 grid. Cubes use the style guide's
isometric projection and shading (top P1, left P2, right P3)."""
import math
INK, P1, P2, P3, A1, A3 = '#34465b', '#e2e8ef', '#b8c3cf', '#8e9faf', '#b9ddf8', '#236ead'
ROUND = 'stroke-linejoin="round" stroke-linecap="round"'

def iso(x, y, z, s, cx, cy):
    return (cx + (x - y) * math.sqrt(3) / 2 * s, cy + (x + y) / 2 * s - (z - 12) * s)

def p(q): return f'{q[0]:.2f} {q[1]:.2f}'

def cube(cx, cy, s):
    c = {k: iso(*v, s, cx, cy) for k, v in {
        'bt': (-12, -12, 24), 'lt': (-12, 12, 24), 'ft': (12, 12, 24), 'rt': (12, -12, 24),
        'lb': (-12, 12, 0), 'fb': (12, 12, 0), 'rb': (12, -12, 0)}.items()}
    line = f'fill="none" stroke="{INK}" stroke-width="2.55" {ROUND}'
    return [
        f'<path d="M {p(c["bt"])} L {p(c["rt"])} L {p(c["ft"])} L {p(c["lt"])} Z" fill="{P1}"/>',
        f'<path d="M {p(c["lt"])} L {p(c["ft"])} L {p(c["fb"])} L {p(c["lb"])} Z" fill="{P2}"/>',
        f'<path d="M {p(c["ft"])} L {p(c["rt"])} L {p(c["rb"])} L {p(c["fb"])} Z" fill="{P3}"/>',
        f'<path d="M {p(c["bt"])} L {p(c["rt"])} L {p(c["rb"])} L {p(c["fb"])} L {p(c["lb"])} L {p(c["lt"])} Z" {line}/>',
        f'<path d="M {p(c["lt"])} L {p(c["ft"])} L {p(c["rt"])} M {p(c["ft"])} L {p(c["fb"])}" {line}/>',
    ]

S = 0.30              # each part: 24 * 0.30 physical units, about 12.5 wide on screen
GAP = 16.8            # centre to centre, side by side on screen: clear gaps between them
Y = 27
parts = []
for k in range(3):
    parts += cube(10.5 + k * GAP, Y, S)
lens_c, lens_r = (10.5 + 2 * GAP, Y + 0.5), 11
handle_a = (lens_c[0] + lens_r * 0.62, lens_c[1] + lens_r * 0.78)
handle_b = (58.5, 51.5)
svg = '\n  '.join(['<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">', '<title>Find patterns</title>'] + parts + [
    f'<path d="M {p(handle_a)} L {p(handle_b)}" fill="none" stroke="{A3}" stroke-width="5.6" {ROUND}/>',
    f'<circle cx="{lens_c[0]:.2f}" cy="{lens_c[1]:.2f}" r="{lens_r}" fill="none" stroke="{A3}" stroke-width="4.25"/>'.replace('/>', f' {ROUND}/>'),
]) + '\n</svg>\n'
open('oprp/icons/find.svg', 'w').write(svg)
