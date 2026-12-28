#!/usr/bin/env python3
"""Query a Quipu pendant (a .pendant.tar.gz or an unpacked directory) with no server.

  pendant.py info <pendant>
  pendant.py questions <pendant>
  pendant.py ask <pendant> <question-name> [--limit N]

Loads export.nt into an in-process RDF store and runs the stored queries the
pendant itself carries in queries.ttl. Read-only: it never writes the pendant.
Uses pyoxigraph when importable (fast), otherwise rdflib (pure Python).
"""
import hashlib, json, os, re, sys, tarfile, tempfile, time

QN = "https://quipu.dev/ontology/"
DCT = "http://purl.org/dc/terms/"
MEMBERS = {"export.nt", "manifest.json", "queries.ttl", "shapes.ttl", "manifest.ttl"}


def unpack(path):
    """Return a directory holding the pendant's files. Only known member names
    are extracted, by basename, so a hostile archive cannot write elsewhere."""
    if os.path.isdir(path):
        return path
    out = tempfile.mkdtemp(prefix="pendant-")
    with tarfile.open(path) as tar:
        for m in tar:
            name = os.path.basename(m.name)
            if m.isfile() and name in MEMBERS:
                with tar.extractfile(m) as src, open(os.path.join(out, name), "wb") as dst:
                    while chunk := src.read(1 << 20):
                        dst.write(chunk)
    return out


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return "sha256:" + h.hexdigest()


def manifest(d):
    with open(os.path.join(d, "manifest.json")) as f:
        return json.load(f)


def questions(d):
    """Parse queries.ttl with rdflib-free regexes: name, description, template."""
    p = os.path.join(d, "queries.ttl")
    if not os.path.exists(p):
        return {}
    text = open(p, encoding="utf-8").read()
    out = {}
    for block in re.split(r"\n\s*\n", text):
        name = re.search(r'quipu:queryName\s+"([^"]+)"', block)
        tmpl = re.search(r'quipu:sparqlTemplate\s+"""(.*?)"""', block, re.S)
        if not (name and tmpl):
            continue
        desc = re.search(r'dct:description\s+"([^"]*)"', block)
        form = re.search(r'quipu:queryForm\s+"([^"]+)"', block)
        out[name.group(1)] = {
            "description": desc.group(1) if desc else "",
            "form": form.group(1) if form else "SELECT",
            "sparql": tmpl.group(1).replace('\\"', '"'),
        }
    return out


class Store:
    def __init__(self, nt_path):
        t = time.time()
        try:
            import pyoxigraph as ox
            self.kind = "pyoxigraph"
            self.s = ox.Store()
            with open(nt_path, "rb") as f:
                self.s.bulk_load(f, ox.RdfFormat.N_TRIPLES)
            self.count = len(self.s)
        except ImportError:
            import rdflib
            self.kind = "rdflib"
            self.s = rdflib.Graph()
            self.s.parse(nt_path, format="nt")
            self.count = len(self.s)
        self.load_s = round(time.time() - t, 2)

    def select(self, sparql, limit):
        t = time.time()
        rows = []
        if self.kind == "pyoxigraph":
            res = self.s.query(sparql)
            names = [v.value for v in res.variables]
            for sol in res:
                rows.append({n: (sol[n].value if sol[n] is not None else None) for n in names})
                if len(rows) >= limit:
                    break
        else:
            res = self.s.query(sparql)
            names = [str(v) for v in res.vars]
            for sol in res:
                rows.append({n: (str(sol[n]) if sol[n] is not None else None) for n in names})
                if len(rows) >= limit:
                    break
        return {"columns": names, "rows": rows, "query_s": round(time.time() - t, 3)}


def main(argv):
    if len(argv) < 3 or argv[1] not in ("info", "questions", "ask"):
        print(__doc__)
        return 2
    cmd, d = argv[1], unpack(argv[2])
    man = manifest(d)
    ident = {
        "share_id": man.get("share_id"),
        "created_at": man.get("created_at"),
        "producer": man.get("producer"),
    }
    if cmd == "info":
        q_ok = sha256(os.path.join(d, "queries.ttl")) == man.get("queries_hash") if os.path.exists(os.path.join(d, "queries.ttl")) else None
        s_ok = sha256(os.path.join(d, "shapes.ttl")) == man.get("shapes_hash") if os.path.exists(os.path.join(d, "shapes.ttl")) else None
        st = Store(os.path.join(d, "export.nt"))
        print(json.dumps({**ident, "engine": st.kind, "facts": st.count, "load_s": st.load_s,
                          "queries_hash_matches_manifest": q_ok, "shapes_hash_matches_manifest": s_ok,
                          "questions": sorted(questions(d))}, indent=1))
        return 0
    qs = questions(d)
    if cmd == "questions":
        print(json.dumps({**ident, "questions": {k: v["description"] for k, v in qs.items()}}, indent=1))
        return 0
    name = argv[3] if len(argv) > 3 else ""
    if name not in qs:
        print(json.dumps({"refused": f"this pendant declares no question named {name!r}", "declared": sorted(qs)}))
        return 1
    limit = int(argv[argv.index("--limit") + 1]) if "--limit" in argv else 25
    st = Store(os.path.join(d, "export.nt"))
    res = st.select(qs[name]["sparql"], limit)
    print(json.dumps({**ident, "question": name, "description": qs[name]["description"], "engine": st.kind,
                      "facts": st.count, "load_s": st.load_s, **res, "row_count_shown": len(res["rows"])}, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
