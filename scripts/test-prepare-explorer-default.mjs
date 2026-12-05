// arming: ci .github/workflows/docs.yml, before building the real engine.
import assert from "node:assert/strict";
import { mkdtemp, mkdir, writeFile, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

for (const mode of ["success", "report", "snapshot", "knowledge", "files", "cleanup"]) {
  test(`preparation preserves ${mode} outcome across cleanup`, async () => {
    const site = await mkdtemp(join(tmpdir(), "prepare-default-test-"));
    try {
      await mkdir(join(site, "pkg"));
      await writeFile(join(site, "pkg/quipu_wasm_explorer_bg.wasm"), "fixture");
      await writeFile(join(site, "repository.pendant.tar.gz"), "fixture");
      await writeFile(join(site, "constellation-queries.js"),
        'export const constellationQueries = () => ({knowledge:"knowledge", files:"files"});');
      await writeFile(join(site, "pkg/quipu_wasm_explorer.js"), `
        const mode = ${JSON.stringify(mode)};
        const report = {shacl_compiled:true, import:{validation:{conforms:true,blocking:false},
          promotion:{eligible:true}}, promotion:{outcome:"promoted"},manifest:{shapes_hash:"fixture"}};
        function fail(phase) { if (mode === phase) throw Error("PRIMARY:" + phase); }
        export default async function init() {}
        export class Explorer {
          static loadPendant() { return new Explorer(); }
          loadReport() { fail("report"); return JSON.stringify(report); }
          verifiedSnapshot() { fail("snapshot"); return new Uint8Array([1]); }
          query(query) { fail(query); return JSON.stringify({rows:[{value:query}]}); }
          free() { if (mode !== "success") throw Error("CLEANUP:borrowed"); }
        }
      `);
      const result = spawnSync(process.execPath,
        [new URL("./prepare-explorer-default.mjs", import.meta.url).pathname, site],
        { encoding: "utf8", timeout: 10000 });
      assert.ifError(result.error);
      if (mode === "success") {
        assert.equal(result.status, 0, result.stderr);
        assert.match(await readFile(join(site, "default-pack-proof.js"), "utf8"), /"value":"files"/);
      } else {
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /CLEANUP:borrowed/);
        if (mode !== "cleanup") {
          assert.match(result.stderr, new RegExp("PRIMARY:" + mode));
          assert.match(result.stderr, /Default explorer failed during/);
          assert.match(result.stderr, /cleanup also failed/);
          assert.ok(result.stderr.lastIndexOf("PRIMARY:" + mode)
            > result.stderr.lastIndexOf("cleanup also failed"));
        }
      }
    } finally { await rm(site, { recursive: true, force: true }); }
  });
}
