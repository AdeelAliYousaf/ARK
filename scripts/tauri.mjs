import { spawn, spawnSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const cliPath = fileURLToPath(new URL("../node_modules/@tauri-apps/cli/tauri.js", import.meta.url));
const args = process.argv.slice(2);

if (args[0] === "dev" && !args.includes("--no-dev-server")) {
  args.push("--no-dev-server");
}

const env = { ...process.env };
if (process.platform === "win32") {
  const cargoBin = [
    env.CARGO_HOME && join(env.CARGO_HOME, "bin"),
    env.USERPROFILE && join(env.USERPROFILE, ".cargo", "bin"),
  ].find((path) => path && existsSync(join(path, "cargo.exe")));
  env.PATH = [dirname(process.execPath), cargoBin, env.PATH].filter(Boolean).join(";");
  const llvm = join(env.ProgramFiles ?? "C:\\Program Files", "LLVM");
  const programFilesX86 = env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)";
  if (!env.LIBCLANG_PATH && existsSync(join(llvm, "bin", "libclang.dll"))) {
    env.LIBCLANG_PATH = join(llvm, "bin");
  }
  const newestDirectory = (path) => {
    if (!existsSync(path)) return undefined;
    const latest = readdirSync(path, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name)
      .sort((a, b) => b.localeCompare(a, undefined, { numeric: true }))[0];
    return latest && join(path, latest);
  };
  if (!env.BINDGEN_EXTRA_CLANG_ARGS && env.LIBCLANG_PATH) {
    const vswhere = join(programFilesX86, "Microsoft Visual Studio", "Installer", "vswhere.exe");
    const visualStudio = spawnSync(vswhere, ["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"], { encoding: "utf8", windowsHide: true }).stdout?.trim();
    const resource = newestDirectory(join(llvm, "lib", "clang"));
    const sdk = newestDirectory(join(programFilesX86, "Windows Kits", "10", "Include"));
    const msvc = visualStudio && newestDirectory(join(visualStudio, "VC", "Tools", "MSVC"));
    if (resource && sdk && msvc) {
      env.BINDGEN_EXTRA_CLANG_ARGS = `-resource-dir="${resource}" -isystem "${join(sdk, "ucrt")}" -isystem "${join(msvc, "include")}"`;
    }
  }
}
const cudaTts = fileURLToPath(new URL("../models/tts/cuda-runtime/", import.meta.url));
const cudaLibraries = [
  "sherpa-onnx-c-api.lib", "sherpa-onnx-c-api.dll", "onnxruntime.lib", "onnxruntime.dll",
  "onnxruntime_providers_cuda.dll", "onnxruntime_providers_shared.dll",
  "cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll", "cudnn64_9.dll",
  "cudnn_adv64_9.dll", "cudnn_cnn64_9.dll", "cudnn_engines_precompiled64_9.dll",
  "cudnn_engines_runtime_compiled64_9.dll", "cudnn_graph64_9.dll",
  "cudnn_heuristic64_9.dll", "cudnn_ops64_9.dll",
];
if (process.platform === "win32" && args[0] === "dev" &&
    cudaLibraries.every((file) => existsSync(join(cudaTts, file)))) {
  env.SHERPA_ONNX_LIB_DIR = cudaTts;
  env.PATH = `${cudaTts};${env.PATH ?? ""}`;
  args.push("--features", "cuda-tts");
}

const child = spawn(process.execPath, [cliPath, ...args], { stdio: "inherit", env });

child.on("error", (error) => {
  console.error("Failed to start the Tauri CLI:", error);
  process.exitCode = 1;
});

child.on("exit", (code) => {
  process.exitCode = code ?? 1;
});
