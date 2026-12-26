// What runs Leap's own voice: ONNX Runtime (MIT, github.com/microsoft/onnxruntime). Pinned, checked, and unpacked to
// clients/app/onnx, or onnx-linux there, which the installer puts beside the app. Run it once before building the app.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const version = "1.32.0";
const [dir, name, lib, sha] = process.platform === "win32"
  ? ["onnx", `onnxruntime-win-x64-${version}.zip`, "onnxruntime.dll", "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127"]
  : ["onnx-linux", `onnxruntime-linux-x64-${version}.tgz`, "libonnxruntime.so", "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503"];
const to = fileURLToPath(new URL(dir, import.meta.url));
const stamp = join(to, "VERSION");
if (existsSync(join(to, lib)) && existsSync(stamp) && readFileSync(stamp, "utf8") === sha) {
  console.log(`ONNX Runtime ${version} already in place`);
  process.exit();
}
const got = await fetch(`https://github.com/microsoft/onnxruntime/releases/download/v${version}/${name}`);
if (!got.ok) throw new Error(`ONNX Runtime: ${got.status}`);
const file = Buffer.from(await got.arrayBuffer());
if (createHash("sha256").update(file).digest("hex") !== sha) throw new Error("ONNX Runtime: the download does not match its pinned sha256");
const tmp = mkdtempSync(join(tmpdir(), "leap-onnx-"));
writeFileSync(join(tmp, "a"), file);
// Windows' own tar opens zip files, the one of Git does not.
const tar = process.platform === "win32" ? join(process.env.SystemRoot, "System32", "tar.exe") : "tar";
execFileSync(tar, ["-xf", "a"], { cwd: tmp });
const from = join(tmp, name.replace(/\.(zip|tgz)$/, ""));
rmSync(to, { recursive: true, force: true });
mkdirSync(to, { recursive: true });
copyFileSync(join(from, "lib", lib), join(to, lib));
for (const f of ["LICENSE", "ThirdPartyNotices.txt"]) copyFileSync(join(from, f), join(to, f));
writeFileSync(stamp, sha);
rmSync(tmp, { recursive: true, force: true });
console.log(`ONNX Runtime ${version} -> ${to}`);
