import { requestModel } from "./model-request.mjs";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile, rename, mkdtemp, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");

export async function fetchModel(manifest, root, download = requestModel) {
  await mkdir(root, { recursive: true });
  const stage = await mkdtemp(join(root, ".download-"));
  const updates = [];
  try {
    for (const { path: name, sha256: expected } of manifest.files) {
      const target = join(root, manifest.directory, name);
      try {
        if (hash(await readFile(target)) === expected) continue;
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
      const url = `https://huggingface.co/${manifest.model}/resolve/${manifest.revision}/${name}`;
      const bytes = await download(url);
      if (hash(bytes) !== expected) throw new Error(`${name}: model checksum differs`);
      const temp = join(stage, name);
      await mkdir(dirname(temp), { recursive: true });
      await writeFile(temp, bytes);
      updates.push({ temp, target });
      console.log(`verified ${name}: ${bytes.length} bytes`);
    }
    // No replacements until every file has passed verification.
    for (const { temp, target } of updates) {
      await mkdir(dirname(target), { recursive: true });
      await rename(temp, target);
    }
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const manifest = JSON.parse(await readFile(new URL("model-assets.json", import.meta.url)));
  await fetchModel(manifest, process.argv[2] ?? "dist/models");
}
