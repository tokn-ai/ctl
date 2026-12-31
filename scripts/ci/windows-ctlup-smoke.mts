import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { appendFile, copyFile, lstat, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { pathToFileURL } from "node:url";
import { windowsAgentTarget, type AgentBundleIdentity } from "../shared/agent-bundle.mts";
import { parseComponent } from "../shared/protocol-contract.mts";
import { updaterBinaryName, updaterManifestName } from "../shared/updater-bundle.mts";
import { assembleWindowsAgentBundleSet } from "./assemble-agent-bundle-set.mts";
import { packageAgentBundle } from "./package-agent-bundle.mts";
import { packageUpdater } from "./package-updater.mts";

const execute = promisify(execFile);

interface Status {
  active: { distribution_id: string; target_triple: string } | null;
  previous: { distribution_id: string } | null;
}

interface InstallationInventory {
  active: string | null;
  active_origin?: { publication_id?: string };
  builds: { bundle_id: string; target_triple: string }[];
  installations: { bundle_id: string; origin?: { publication_id?: string } }[];
  previous: string | null;
}

interface HostCatalog {
  document: { hosts: { name: string; remote_info?: { remote_id: string; agent_version: string } }[] };
}

export async function json(program: string, args: string[], options: { timeout_ms?: number } = {}): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"] });
    const stdout: Buffer[] = [];
    let stdout_bytes = 0;
    let stderr = Buffer.alloc(0);
    let failure: Error | undefined;
    const timer = setTimeout(() => {
      failure ??= new Error("Command timed out");
      child.kill();
      child.stdout.destroy();
      child.stderr.destroy();
    }, options.timeout_ms ?? 120_000);
    child.stdout.on("data", (chunk: Buffer) => {
      stdout_bytes += chunk.length;
      if (stdout_bytes > 1024 * 1024) {
        failure ??= new Error("Command JSON exceeded the 1 MiB output limit");
        child.kill();
        child.stdout.destroy();
        child.stderr.destroy();
      } else stdout.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      // Progress can exceed a megabyte during a large verified upload. Drain it
      // continuously while retaining the tail needed to explain a failure.
      stderr = Buffer.concat([stderr, chunk]).subarray(-32 * 1024);
    });
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      if (failure || code !== 0) {
        const reason = failure?.message ?? `Command exited ${signal ?? code}`;
        reject(new Error(`${reason}: ${program}\n${stderr.toString("utf8").trim()}`));
        return;
      }
      try { resolve(JSON.parse(Buffer.concat(stdout).toString("utf8"))); }
      catch (error) { reject(error); }
    });
  });
}

async function inventory(program: string, target: string[]): Promise<InstallationInventory> {
  return await json(program, ["status", ...target, "--json"]) as InstallationInventory;
}

async function status(program: string, target: string[]): Promise<Status> {
  const selected = await inventory(program, target);
  assert.equal(selected.previous, null);
  if (!selected.active) return { active: null, previous: null };
  const build = selected.builds.find(({ bundle_id }) => bundle_id === selected.active);
  assert.ok(build);
  const publication_id = selected.active_origin?.publication_id;
  assert.ok(publication_id);
  return { active: { distribution_id: publication_id, target_triple: build.target_triple }, previous: null };
}

async function bootstrapFiles(home: string): Promise<string[]> {
  const names = await readdir(join(home, ".tokn", "ctl", "ctlup", "staging")).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return [];
    throw error;
  });
  return names.filter((name) => /^(ctlup-[0-9a-f]{32}\.exe|\.ctlup-fetch-[0-9a-f]{32})$/i.test(name)).sort();
}

async function verifyDesktopSetup(destination: string, bundle: string, bundle_id: string): Promise<void> {
  const prefix = "ssh_auth::windows::tests::openssh_";
  await execute("cargo", ["build", "--locked", "-p", "ctmux-app", "--bin", "ctmux-app"], { timeout: 600_000 });
  const { stdout } = await execute("cargo", [
    "test", "--locked", "-p", "ctmux-app", "--lib", prefix, "--", "--ignored", "--test-threads=1", "--color", "never",
  ], {
    env: {
      ...process.env,
      CTL_TEST_SSH_HOST: destination,
      CTL_TEST_ASKPASS_APP: resolve("target/debug/ctmux-app.exe"),
      CTL_TEST_WINDOWS_DESKTOP_BUNDLE: bundle,
      CTL_TEST_WINDOWS_DESKTOP_BUNDLE_ID: bundle_id,
    },
    timeout: 600_000,
  });
  for (const test of ["prompts_only_for_new_host_keys", "setup_installs_and_reconnects_windows_target"]) {
    assert.ok(stdout.split(/\r?\n/).includes(`test ${prefix}${test} ... ok`), stdout);
  }
  console.log("Windows desktop verified SSH host trust, installed the component bundle and reconnected.");
}

async function main(): Promise<void> {
  if (process.platform !== "win32" || process.env.GITHUB_ACTIONS !== "true") throw new Error("Run this fixture on an ephemeral GitHub Windows runner");
  if (process.env.CTL_DATA_DIR || process.env.CTL_CONFIG_DIR) {
    throw new Error("Unset CTL_DATA_DIR and CTL_CONFIG_DIR to test the default Windows storage paths");
  }
  const [binaries, packages, destination, saved_host, ...extra] = process.argv.slice(2);
  if (!binaries || !packages || !!destination !== !!saved_host || extra.length) {
    throw new Error("usage: windows-ctlup-smoke.mts BINARY_DIRECTORY PACKAGE_DIRECTORY|- [SSH_DESTINATION SAVED_HOST]");
  }
  const binary_directory = resolve(binaries);
  const manager = join(binary_directory, "ctlup.exe");
  const build = parseComponent(await json(manager, ["--component-info"])).build;
  assert.ok(build.source_revision);
  const base_identity = { app_version: build.version, git_revision: build.source_revision };
  const target = destination ? ["--ssh", destination, "--remote-platform", "windows"] : [];
  const home = homedir();
  const root = join(home, ".tokn", "ctl");
  const managed_entries = ["bin", "ctlup"];
  const clear_managed_entries = async (): Promise<void> => {
    for (const entry of managed_entries) await rm(join(root, entry), { recursive: true, force: true, maxRetries: 3 });
  };
  for (const entry of managed_entries) {
    const existing = await lstat(join(root, entry)).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== "ENOENT") throw error;
      return undefined;
    });
    assert.equal(existing, undefined, `Refusing to replace existing managed state: ${entry}`);
  }
  const fixture_root = resolve("target");
  await mkdir(fixture_root, { recursive: true });
  const fixture = await mkdtemp(join(fixture_root, "windows-ctlup-smoke-"));
  let catalog_restore: { path: string; contents: Buffer } | undefined;
  try {
    const preview = `${build.version}-dev.${build.source_revision.slice(0, 12)}`;
    const first_packages = packages === "-" ? join(fixture, "first packages") : resolve(packages);
    const first_id = packages === "-" ? preview : JSON.parse(await readFile(join(first_packages, updaterManifestName(windowsAgentTarget)), "utf8")).bundle_id;
    const first: AgentBundleIdentity = { ...base_identity, bundle_id: first_id };
    if (packages === "-") {
      const first_options = { ...first, target: windowsAgentTarget, binary_directory, output_directory: first_packages };
      await packageAgentBundle(first_options);
      await packageUpdater(first_options);
    }
    const second: AgentBundleIdentity = { ...base_identity, bundle_id: first.bundle_id === preview ? build.version : preview };
    const second_packages = join(fixture, "second packages");
    const second_options = { ...second, target: windowsAgentTarget, binary_directory, output_directory: second_packages };
    await packageAgentBundle(second_options);
    // A distinct updater digest proves a retained install keeps the running
    // manager. The publication transfer fixture uses these bytes separately.
    const alternate_directory = join(fixture, "alternate updater");
    await mkdir(alternate_directory);
    const alternate_manager = join(alternate_directory, "ctlup.exe");
    await copyFile(manager, alternate_manager);
    await appendFile(alternate_manager, "ctlup smoke test\n");
    const alternate = await packageUpdater({ ...second_options, binary_directory: alternate_directory });
    const first_bundle = join(fixture, "first bundle");
    const second_bundle = join(fixture, "second bundle");
    await assembleWindowsAgentBundleSet(first, first_packages, first_bundle);
    await assembleWindowsAgentBundleSet(second, second_packages, second_bundle);
    const bootstrap = join(first_bundle, updaterBinaryName(first, windowsAgentTarget));
    const installed = join(root, "bin", "ctlup.exe");
    const initial_digest = createHash("sha256").update(await readFile(bootstrap)).digest("hex");
    assert.notEqual(alternate.sha256, initial_digest);
    const assert_digest = async (expected: string): Promise<void> => {
      const { stdout } = await execute(installed, ["updater-digest"], { timeout: 30_000 });
      assert.equal(stdout.trim(), expected);
    };
    const before_bootstrap = await bootstrapFiles(home);
    const list_sessions = destination ? ["--destination", destination, "--remote-platform", "windows", "ctmux", "list"] : ["ctmux", "list"];

    assert.deepEqual(await status(bootstrap, target), { active: null, previous: null });
    if (destination) {
      await assert.rejects(execute(join(binary_directory, "ctl.exe"), list_sessions, { timeout: 30_000 }));
      await verifyDesktopSetup(destination, first_bundle, first.bundle_id);
    }
    await json(bootstrap, ["install", ...target, "--from", first_bundle, "--json"]);
    await assert_digest(initial_digest);
    assert.deepEqual(await bootstrapFiles(home), before_bootstrap);
    const initial = await status(installed, target);
    assert.equal(initial.active?.distribution_id, first.bundle_id);
    assert.equal(initial.active?.target_triple, windowsAgentTarget);
    assert.equal(initial.previous, null);
    const ctl = join(root, "bin", "ctl.exe");
    assert.equal(parseComponent(await json(ctl, ["--component-info"])).build.source_revision, build.source_revision);
    let pinned_target = target;
    let set_pin: ((remote_id: string) => Promise<void>) | undefined;
    let account_id: string | undefined;
    if (destination) {
      await execute(ctl, list_sessions, { timeout: 30_000 });
      const path = process.env.CTL_HOSTS_PATH;
      assert.ok(path);
      const contents = await readFile(path);
      catalog_restore = { path, contents };
      const catalog = JSON.parse(contents.toString("utf8")) as HostCatalog;
      const host = catalog.document.hosts.find((entry) => entry.name === saved_host);
      assert.ok(host);
      account_id = await readFile(join(root, "remote-id"), "ascii");
      set_pin = async (remote_id: string) => {
        host.remote_info = { remote_id, agent_version: build.version };
        await writeFile(path, JSON.stringify(catalog));
      };
      await set_pin(account_id);
      pinned_target = ["--host", saved_host];
    }

    const retain = ["install", ...pinned_target, "--from", second_bundle, "--json"];
    const assert_retained = async (): Promise<string> => {
      const [receipt] = await json(installed, retain) as { activated: boolean; result: { bundle_id: string } }[];
      assert.equal(receipt.activated, false);
      const retained = await inventory(installed, pinned_target);
      assert.notEqual(retained.active, receipt.result.bundle_id);
      assert.ok(retained.builds.some(({ bundle_id, target_triple }) =>
        bundle_id === receipt.result.bundle_id && target_triple === windowsAgentTarget));
      assert.ok(retained.installations.some(({ bundle_id, origin }) =>
        bundle_id === receipt.result.bundle_id && origin?.publication_id === second.bundle_id));
      assert.deepEqual(await status(installed, pinned_target), initial);
      await assert_digest(initial_digest);
      return receipt.result.bundle_id;
    };
    const second_bundle_id = await assert_retained();
    assert.deepEqual(await bootstrapFiles(home), before_bootstrap);
    if (set_pin && account_id) {
      await set_pin(randomUUID());
      await assert.rejects(status(installed, pinned_target), /SSH account identity changed/i);
      await assert.rejects(json(installed, retain), /different remote environment/i);
      assert.deepEqual(await status(installed, target), initial);
      await set_pin(account_id);
    }
    if (destination) assert.equal(await assert_retained(), second_bundle_id);

    // The SSH fixture uses the same Windows account as this runner.
    const selection = await json(installed, ["default", second.bundle_id, "--json"]) as {
      selector: string;
      runtime: { bundle_id: string };
    };
    assert.equal(selection.selector, second.bundle_id);
    assert.equal(selection.runtime.bundle_id, second_bundle_id);
    const updated = await status(installed, pinned_target);
    assert.deepEqual(updated.active, { distribution_id: second.bundle_id, target_triple: windowsAgentTarget });
    await assert_digest(initial_digest);
    assert.deepEqual(await bootstrapFiles(home), before_bootstrap);

    if (destination) {
      assert.ok(account_id);
      // Seed the publication fixture with its exact expected updater digest.
      // Selecting the updater separately keeps this independent of runtime retention.
      const packaged_alternate = join(second_bundle, updaterBinaryName(second, windowsAgentTarget));
      await execute(packaged_alternate, ["install-manager"], { timeout: 30_000 });
      await assert_digest(alternate.sha256);
      const test = "ssh_install::published::tests::windows_openssh_streams_each_cached_publication_artifact";
      const result = await execute("cargo", ["test", "--locked", "-p", "ctl-client", "--lib", test, "--", "--ignored", "--exact", "--color", "never"], {
        env: { ...process.env, CTL_TEST_SSH_HOST: destination, CTL_TEST_WINDOWS_DESKTOP_BUNDLE: second_bundle, CTL_TEST_WINDOWS_ACCOUNT_ID: account_id },
        timeout: 600_000,
      });
      assert.ok(result.stdout.split(/\r?\n/).includes(`test ${test} ... ok`), result.stdout);
      assert.deepEqual(await status(installed, pinned_target), updated);
      assert.deepEqual(await bootstrapFiles(home), before_bootstrap);
    }
    console.log(`Windows ctlup retention and default switching passed${destination ? " over OpenSSH" : ""}.`);
  } finally {
    if (catalog_restore) await writeFile(catalog_restore.path, catalog_restore.contents);
    await rm(fixture, { recursive: true, force: true, maxRetries: 3 });
    await clear_managed_entries();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error: unknown) => {
    console.error(error);
    process.exitCode = 1;
  });
}
