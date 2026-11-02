#!/usr/bin/env python3
"""Search quality and latency: lexical only vs hybrid with EmbeddingGemma.

Builds a synthetic journal in a temp --home: the 51 labelled items in
tests/fixtures/search-quality/labelled.jsonl plus seeded filler (git
commits, shell lines, notes, transcripts). Runs the 37 queries in
queries.json through `fatfish search` and `fatfish context`, first with no
vectors (lexical only), then after `embed --install-model`,
`--install-runtime` and `embed --backfill` (hybrid). Prints recall@5,
recall@10, MRR and p50/p95 wall time per CLI call, then times the embed
path in process through the ignored real_model_smoke test.

Never reads FATFISH_HOME or a real journal. The model is not in the repo:
see docs/embeddings.md for where to get it. Every fatfish and cargo child
gets ORT_DISABLE_TELEMETRY=1: the pinned ONNX Runtime 1.31.0 otherwise
tries to send its own telemetry (docs/embeddings.md, known issue).

Usage:
  python3 scripts/bench-quality.py --model DIR --runtime FILE
      [--filler 3000] [--repeat 3] [--seed 5] [--json OUT]
  python3 scripts/bench-quality.py --lexical-only
"""
import argparse, datetime as dt, json, os, random, shutil, statistics
import subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FIX = os.path.join(ROOT, "tests", "fixtures", "search-quality")

VERBS = ["Fix", "Add", "Refactor", "Tidy", "Document", "Remove", "Rename", "Speed up", "Test"]
PARTS = ["config loader", "CLI flag parser", "audit log", "health check", "metrics exporter",
         "job queue", "cron runner", "file watcher", "plugin loader", "graph view",
         "comment thread", "markdown preview", "tag editor", "avatar upload", "sidebar",
         "user profile page", "release script", "changelog generator", "tokenizer",
         "retry helper", "error formatter", "admin table", "pagination", "theme colours",
         "keyboard shortcuts", "websocket client", "upload progress bar", "backup job",
         "permissions check", "team invites", "map widget", "image cropper", "chart legend",
         "date picker", "csv importer", "search box", "notification bell", "zip extractor"]
DETAILS = ["handle empty input", "off-by-one at the last page", "drop an unused helper",
           "split into smaller functions", "clearer error message", "avoid a double read",
           "log the request id", "keep the old behaviour behind a flag", "plain ASCII output",
           "cache the parsed result", "skip hidden files", "close the handle on error",
           "make the order stable", "trim trailing whitespace", "respect the limit argument",
           "one allocation per call", "use the shared clock", "guard against a null owner"]
BODIES = ["", "", "Small change, no behaviour change elsewhere.",
          "The old code assumed one writer at a time.",
          "Found while reviewing the {p}. Adds a regression case.",
          "Follow-up to last week's cleanup of the {p}."]
CRATES = ["core", "cli", "api", "web", "worker", "store", "auth", "jobs"]
SHELL = ["cargo test -p {c} {w}", "cargo build --release -p {c}", "git checkout -b {w}-{n}",
         "git log --oneline -n {n}", "rg '{w}' src/{c}", "make {w}", "npm run {w}",
         "ls -la build/{c}", "vim src/{c}/{w}.rs", "git diff HEAD~{n} -- src/{c}",
         "pytest tests/test_{w}.py -k {w}", "just {w} {c}", "cd ~/src/{c} && git pull",
         "tail -n {n} logs/{c}.log", "du -sh target/{c}", "kill -HUP {n}0{n}"]
WORDS = ["lint", "fmt", "check", "bench", "parser", "router", "sidebar", "tags", "queue",
         "watcher", "preview", "legend", "picker", "invite", "export_ui", "upload", "cropper"]
ASKS = ["Can you rename the {w} in the {p} so it reads better?",
        "The {p} looks wrong after the last change, can you check it?",
        "Write a test for the {p} that covers {d}.",
        "Why does the {p} need {d}? Explain the trade-off.",
        "Please refactor the {p}: {d}.",
        "Summarise what changed in the {p} this week."]
NOTES = ["{P}: {d}. Next: look at the {q}.", "Idea: the {p} could reuse the {q}.",
         "Reminder: review the {p} change before Friday.",
         "{P} works again after {d}.", "Open question: should the {p} own the {q}?"]


def filler(n, rng):
    out, kinds = [], (["git"] * 4 + ["shell"] * 3 + ["note"] * 2 + ["transcript"] * 2)
    for i in range(n):
        kind = kinds[i % len(kinds)]
        p, q, d = rng.choice(PARTS), rng.choice(PARTS), rng.choice(DETAILS)
        w, c, k = rng.choice(WORDS), rng.choice(CRATES), rng.randint(2, 9)
        if kind == "git":
            body = rng.choice(BODIES).format(p=p)
            text = f"{rng.choice(VERBS)} {p}: {d}" + (f"\n\n{body}" if body else "")
        elif kind == "shell":
            text = rng.choice(SHELL).format(c=c, w=w, n=k)
        elif kind == "note":
            text = rng.choice(NOTES).format(P=p[0].upper() + p[1:], p=p, q=q, d=d)
        else:
            text = rng.choice(ASKS).format(p=p, d=d, w=w)
        out.append({"key": f"filler-{i}", "feeder": kind, "text": text})
    return out


def line(item, i, rng, now):
    kind, key = item["feeder"], item["key"]
    ref = "%040x" % rng.getrandbits(160) if kind == "git" else f"{key}-{i}"
    o = {"v": 1, "feeder": kind, "text": item["text"], "ref": ref}
    if kind != "note":
        o["locator"] = rng.choice(["shop", "api", "infra", "app"])
    if kind == "git":
        o["captured"] = (now - dt.timedelta(minutes=rng.randint(10, 29 * 24 * 60))
                         ).strftime("%Y-%m-%dT%H:%M:%SZ")
    return o


def pct(xs, q):
    xs = sorted(xs)
    return xs[round((len(xs) - 1) * q)]


class Bench:
    def __init__(self, binary, home):
        self.binary, self.home = binary, home
        self.env = {k: v for k, v in os.environ.items() if k != "FATFISH_HOME"}
        self.env["ORT_DISABLE_TELEMETRY"] = "1"

    def run(self, *args, stdin=None, check=True):
        r = subprocess.run([self.binary, "--home", self.home, *args], input=stdin,
                           capture_output=True, text=True, env=self.env)
        if check and r.returncode != 0:
            sys.exit(f"fatfish {' '.join(args[:2])} exited {r.returncode}: {r.stderr.strip()}")
        return r


def build(args):
    if args.bin:
        return args.bin
    subprocess.run(["cargo", "build", "--release", "--locked", "--quiet", "--bin", "fatfish"],
                   cwd=ROOT, check=True)
    return os.path.join(ROOT, "target", "release", "fatfish")


def seed(bench, items, rng):
    bench.run("init")
    for source in ["git", "notes", "shell", "transcripts"]:
        bench.run("source", "enable", source)
    now = dt.datetime.now(dt.timezone.utc)
    lines = [line(item, i, rng, now) for i, item in enumerate(items)]
    by_id, by_ref = {}, {}
    for start in range(0, len(lines), 500):
        chunk = lines[start:start + 500]
        out = bench.run("ingest", "--json",
                        stdin="".join(json.dumps(o) + "\n" for o in chunk)).stdout
        for o, item, result in zip(chunk, items[start:start + 500], out.splitlines()):
            result = json.loads(result)
            assert result["status"] == "ok", result
            by_id[result["id"]] = item["key"]
            short = {"git": o["ref"][:7], "note": o["ref"][:24]}.get(o["feeder"], result["id"][:7])
            by_ref[f"{o['feeder']} {short}"] = item["key"]
    return by_id, by_ref


def ranked(bench, mode, q, by_id, by_ref):
    started = time.perf_counter()
    if mode == "search":
        r = bench.run("search", *q.split(), "--json", "--limit", "10", check=False)
        hits = [json.loads(l) for l in r.stdout.splitlines()]
        if any("id" not in h for h in hits):
            sys.exit(f"unexpected search output for {q!r}: {r.stdout[:300]}")
        keys = [by_id[h["id"]] for h in hits]
    else:
        r = bench.run("context", *q.split(), "--budget", "4000", check=False)
        keys = [by_ref[l[3:l.index("]")]] for l in r.stdout.splitlines() if l.startswith("- [")]
    ms = (time.perf_counter() - started) * 1000
    if r.returncode not in (0, 1):
        sys.exit(f"fatfish {mode} {q!r} exited {r.returncode}: {r.stderr.strip()}")
    return keys, ms


def score(bench, queries, by_id, by_ref, repeat):
    out = {}
    for mode in ["search", "context"]:
        ranked(bench, mode, queries[0]["q"], by_id, by_ref)  # warm the page cache
        rows, times, noise = {"all": [], "keyword": [], "paraphrase": []}, [], []
        for query in queries:
            for _ in range(repeat):
                keys, ms = ranked(bench, mode, query["q"], by_id, by_ref)
                times.append(ms)
            rel = set(query["relevant"])
            if not rel:
                noise.append(len(keys))
                continue
            first = next((i + 1 for i, k in enumerate(keys[:10]) if k in rel), None)
            row = (len(rel & set(keys[:5])) / len(rel), len(rel & set(keys[:10])) / len(rel),
                   1 / first if first else 0.0, len(keys) == 0)
            rows["all"].append(row)
            rows[query["kind"]].append(row)
        out[mode] = {
            kind: {"n": len(r), "recall@5": statistics.mean(x[0] for x in r),
                   "recall@10": statistics.mean(x[1] for x in r),
                   "mrr": statistics.mean(x[2] for x in r),
                   "zero_hits": sum(x[3] for x in r)}
            for kind, r in rows.items()}
        out[mode]["latency_ms"] = {"n": len(times), "p50": pct(times, 0.5), "p95": pct(times, 0.95)}
        out[mode]["negative_hits"] = noise
    return out


def embed_path(model, runtime, queries, items):
    texts = {"queries": [q["q"] for q in queries],
             "documents": [i["text"] for i in items[:200]]}
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump(texts, f)
    env = dict(os.environ, FATFISH_MODEL_DIR=model, FATFISH_ORT_LIB=runtime,
               FATFISH_BENCH_TEXTS=f.name, ORT_DISABLE_TELEMETRY="1")
    env.pop("FATFISH_HOME", None)
    r = subprocess.run(["cargo", "test", "--release", "--locked", "--quiet", "--lib",
                        "journal::tests::hybrid::real_model_smoke", "--", "--exact",
                        "--ignored", "--nocapture"], cwd=ROOT, env=env,
                       capture_output=True, text=True)
    os.unlink(f.name)
    for l in r.stdout.splitlines():
        if l.startswith("bench-embed "):
            return json.loads(l[len("bench-embed "):])
    print(f"embed timing failed ({r.returncode}): {r.stderr[-800:]}", file=sys.stderr)
    return None


def table(results):
    print("| pass | mode | queries | recall@5 | recall@10 | MRR | zero hits | p50 ms | p95 ms |")
    print("|---|---|---|---|---|---|---|---|---|")
    for name, res in results.items():
        for mode in ["search", "context"]:
            lat = res[mode]["latency_ms"]
            for kind in ["all", "keyword", "paraphrase"]:
                m = res[mode][kind]
                timing = f"{lat['p50']:.0f} | {lat['p95']:.0f}" if kind == "all" else " | "
                print(f"| {name} | {mode} | {kind} ({m['n']}) | {m['recall@5']:.2f} | "
                      f"{m['recall@10']:.2f} | {m['mrr']:.2f} | {m['zero_hits']} | {timing} |")
    for name, res in results.items():
        for mode in ["search", "context"]:
            print(f"{name} {mode}: hits for the 3 negative queries {res[mode]['negative_hits']}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--model", help="directory with the pinned EmbeddingGemma files")
    ap.add_argument("--runtime", help="the pinned libonnxruntime file")
    ap.add_argument("--lexical-only", action="store_true")
    ap.add_argument("--bin", help="a fatfish binary; default builds target/release")
    ap.add_argument("--filler", type=int, default=3000)
    ap.add_argument("--repeat", type=int, default=3)
    ap.add_argument("--seed", type=int, default=5)
    ap.add_argument("--json", help="also write the results here")
    ap.add_argument("--keep", action="store_true", help="keep the temp home")
    args = ap.parse_args()
    if not args.lexical_only and not (args.model and args.runtime):
        ap.error("pass --model and --runtime, or --lexical-only")
    rng = random.Random(args.seed)
    labelled = [json.loads(l) for l in open(os.path.join(FIX, "labelled.jsonl"))]
    queries = json.load(open(os.path.join(FIX, "queries.json")))
    items = labelled + filler(args.filler, rng)
    rng.shuffle(items)
    home = tempfile.mkdtemp(prefix="fatfish-quality-")
    try:
        bench = Bench(build(args), home)
        by_id, by_ref = seed(bench, items, rng)
        report = {"items": len(items), "queries": len(queries), "seed": args.seed}
        results = {"lexical": score(bench, queries, by_id, by_ref, args.repeat)}
        if not args.lexical_only:
            bench.run("embed", "--install-model", args.model)
            bench.run("embed", "--install-runtime", args.runtime)
            started = time.perf_counter()
            bench.run("embed", "--backfill")
            secs = time.perf_counter() - started
            report["backfill"] = {"seconds": secs, "ms_per_item": secs * 1000 / len(items)}
            results["hybrid"] = score(bench, queries, by_id, by_ref, args.repeat)
        report["results"] = results
        print(f"{len(items)} items, {len(queries)} queries, seed {args.seed}")
        table(results)
        sys.stdout.flush()
        if not args.lexical_only:
            report["embed_path"] = embed_path(args.model, args.runtime, queries, items)
        for key in ["backfill", "embed_path"]:
            if key in report:
                print(key, json.dumps(report[key]))
        if args.json:
            with open(args.json, "w") as f:
                json.dump(report, f, indent=1)
    finally:
        if args.keep:
            print("home", home)
        else:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    main()
