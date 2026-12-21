#!/usr/bin/env python3
"""Deterministic benchmark inputs for bench/json (no third-party data).

Each generator returns UTF-8 bytes of one valid JSON text of roughly
`size` bytes. `python3 bench/json/inputs.py DIR` writes them all to DIR.
"""
import json, os, random, sys

FIRST = ["Ada", "Grace", "Alan", "Edsger", "Barbara", "Donald", "Frances", "Ken", "Margaret", "Niklaus", "Zoë", "José", "Søren", "Łukasz", "Chloé"]
LAST = ["Lovelace", "Hopper", "Turing", "Dijkstra", "Liskov", "Knuth", "Allen", "Thompson", "Hamilton", "Wirth", "Müller", "García", "Nørgaard"]
WORDS = ["alpha", "beta", "gamma", "delta", "kernel", "parser", "proof", "native", "buffer", "vector", "token", "stream"]
CITIES = ["Zürich", "Kraków", "São Paulo", "Reykjavík", "Москва", "東京", "Αθήνα", "القاهرة", "Lagos", "Montréal"]


def records(size, rng):
    """An array of user records, pretty-printed: the shape of a typical API response."""
    out, n = [], 0
    while n < size:
        first, last = rng.choice(FIRST), rng.choice(LAST)
        r = {
            "id": len(out) + 1,
            "uuid": "%08x-%04x-4%03x-a%03x-%012x" % (rng.getrandbits(32), rng.getrandbits(16), rng.getrandbits(12), rng.getrandbits(12), rng.getrandbits(48)),
            "name": f"{first} {last}",
            "email": f"{first.lower()}.{last.lower()}@example.com",
            "active": rng.random() < 0.7,
            "score": round(rng.uniform(0, 100), 2),
            "balance": rng.randint(-10000, 1000000) / 100,
            "tags": rng.sample(WORDS, rng.randint(0, 4)),
            "address": {"street": f"{rng.randint(1, 999)} {rng.choice(WORDS).title()} St", "city": rng.choice(CITIES), "zip": "%05d" % rng.randint(0, 99999)},
            "manager": None if rng.random() < 0.5 else rng.randint(1, 1000),
            "note": "Line one\nLine two \"quoted\" \\ tab\t end" if rng.random() < 0.1 else "",
        }
        s = json.dumps(r, ensure_ascii=False, indent=2)
        out.append(s)
        n += len(s.encode()) + 4
    return ("[\n" + ",\n".join(out) + "\n]").encode()


def deep(size, rng):
    """Many small trees nested 40 to 200 levels deep, mixing arrays and objects."""
    parts, n = [], 0
    while n < size:
        d = rng.randint(40, 200)
        open_, close = [], []
        for level in range(d):
            if rng.random() < 0.5:
                open_.append('{"k%d":' % (level % 10))
                close.append("}")
            else:
                open_.append("[%d," % level if rng.random() < 0.3 else "[")
                close.append("]")
        s = "".join(open_) + "true" + "".join(reversed(close))
        parts.append(s)
        n += len(s) + 1
    return ("[" + ",".join(parts) + "]").encode()


def strings(size, rng):
    """Long strings: mostly multi-byte UTF-8 text, with escapes."""
    alphabet = "abcdefghijklmnopqrstuvwxyz      ABCDEFGHIJ0123456789.,;:!?-" + "éèàüößñçøå" + "中文字符日本語한국어" + "Ωπλ∑∫√" + "😀🚀🎉"
    parts, n = [], 0
    while n < size:
        k = rng.randint(20, 400)
        s = "".join(rng.choice(alphabet) for _ in range(k))
        if rng.random() < 0.3:
            s = s.replace(" ", "\\n", 2).replace("a", '\\"', 1).replace("b", "\\u00e9", 1)
        parts.append('"' + s + '"')
        n += len(parts[-1].encode()) + 2
    return ("[" + ",\n".join(parts) + "]").encode()


def numbers(size, rng):
    """Coordinate pairs and readings: the shape of GeoJSON or telemetry."""
    parts, n = [], 0
    while n < size:
        ring = ",".join("[%.6f,%.6f]" % (rng.uniform(-180, 180), rng.uniform(-90, 90)) for _ in range(rng.randint(5, 50)))
        reading = ",".join(rng.choice(["%d" % rng.randint(-100000, 100000), "%.3e" % rng.uniform(-1e10, 1e10), "%g" % rng.random(), "0", "-0.5"]) for _ in range(10))
        s = '{"ring":[%s],"readings":[%s]}' % (ring, reading)
        parts.append(s)
        n += len(s) + 1
    return ("[" + ",".join(parts) + "]").encode()


INPUTS = {"records": records, "deep": deep, "strings": strings, "numbers": numbers}


def write_all(directory, size=4_000_000):
    os.makedirs(directory, exist_ok=True)
    paths = {}
    for name, gen in INPUTS.items():
        data = gen(size, random.Random(f"bench-json-{name}"))
        json.loads(data)  # every input is valid JSON
        p = os.path.join(directory, f"{name}.json")
        with open(p, "wb") as f:
            f.write(data)
        paths[name] = p
    return paths


if __name__ == "__main__":
    for name, p in write_all(sys.argv[1] if len(sys.argv) > 1 else "out/bench-json/inputs").items():
        print(name, p, os.path.getsize(p))
