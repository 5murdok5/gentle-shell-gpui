// Run with node --test scripts/control-paths.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import vm from "node:vm";

const app = "C:\\Program Files\\Gentle Shell\\gentle-shell-gpui.exe";
const shot = "C:\\Users\\A B\\Temp\\gentle-screen-1.jpg";
const paths = new Map([
  [app, "/drives/c/Program Files/Gentle Shell/gentle-shell-gpui.exe"],
  [shot, "/drives/c/Users/A B/Temp/gentle-screen-1.jpg"],
]);

// Run the standalone template with a fake host, without opening a desktop.
function load(tool, platform, exe, result, { failShot, convert, launchError } = {}) {
  const read = file => readFileSync(new URL("../crates/app/src/" + file, import.meta.url), "utf8");
  const template = read("features/" + tool + "/gentle-" + tool + ".ts");
  const source = template.replace("__GENTLE_APP__", JSON.stringify(exe))
    .replace("// __HOST_PATH__", () => read("shared/host-path.ts"));
  const calls = [];
  let execute;
  const register = vm.runInNewContext(stripTypeScriptTypes(source)
    .replace(/^import .*$/gm, "").replace("export default function", "(function") + ")", {
    process: { platform },
    Type: new Proxy({}, { get: () => () => {} }),
    StringEnum: () => {},
    execFile(file, args, options, callback) {
      if (file === "/usr/bin/wslpath") {
        assert.equal(args[0], "-u");
        const path = convert ? convert(args[1], options.signal) : paths.get(args[1]);
        if (!path || (failShot && args[1] === shot)) return callback(new Error("conversion failed"));
        return callback(null, path + "\n", "");
      }
      calls.push([file, ...args]);
      if (launchError) return callback(launchError, "", "");
      callback(null, JSON.stringify({ ok: result }), "");
    },
    fs: {
      async readFile(path) { calls.push(["read", path]); return Buffer.from("image"); },
      async rm(path) { calls.push(["rm", path]); },
    },
  });
  register({ registerTool(tool) { execute = tool.execute; } });
  return { calls, run: (op, signal) => execute("id", { op }, signal) };
}

for (const [tool, op] of [["screen", "windows"], ["browser", "tabs"]]) {
  for (const [platform, exe, expected] of [
    ["linux", app, paths.get(app)],
    ["win32", app, app],
    ["linux", "/opt/gentle-shell", "/opt/gentle-shell"],
  ]) {
    test(tool + " " + op + " on " + platform + ": " + exe, async () => {
      const host = load(tool, platform, exe, {});
      await host.run(op);
      assert.deepEqual(host.calls, [[expected, "--" + tool, "--json", JSON.stringify({ op })]]);
    });
  }

  test(tool + " removes a screenshot even when cancelled during conversion", async () => {
    const controller = new AbortController();
    const host = load(tool, "linux", "/opt/app", { path: shot }, {
      convert(path) {
        controller.abort();
        return paths.get(path);
      },
    });
    await assert.rejects(host.run("screenshot", controller.signal), { name: "AbortError" });
    assert.deepEqual(host.calls.slice(1), [["rm", paths.get(shot)]]);
  });

  test(tool + " reads and removes the same translated screenshot", async () => {
    const host = load(tool, "linux", app, { path: shot });
    const answer = await host.run("screenshot");
    assert.equal(answer.content[1].data, "aW1hZ2U=");
    assert.deepEqual(host.calls.slice(1), [["read", paths.get(shot)], ["rm", paths.get(shot)]]);
  });
}

test("a failed screenshot conversion does not turn a completed click into a failed click", async () => {
  const host = load("screen", "linux", app, { screenshot: { path: shot } }, { failShot: true });
  const answer = JSON.parse((await host.run("click")).content[0].text);
  assert.equal(answer.done, true);
  assert.match(answer.screenshot_error, /conversion failed/);
  assert.equal(host.calls.length, 1);
});

test("screen explains WSL interop when the translated app cannot start", async () => {
  const launchError = Object.assign(new Error("spawn ENOENT"), { code: "ENOENT" });
  const host = load("screen", "linux", app, {}, { launchError });
  await assert.rejects(host.run("windows"), /Windows interop/);
});

test("browser never reads or removes a multiline wslpath result", async () => {
  const host = load("browser", "linux", "/opt/app", { path: shot }, {
    convert: () => "/tmp/one\n/tmp/two",
  });
  await assert.rejects(host.run("screenshot"), /absolute/);
  assert.equal(host.calls.length, 1);
});

test("cancelling during translation stops browser launch", async () => {
  const controller = new AbortController();
  const host = load("browser", "linux", app, {}, {
    convert(path, signal) {
      assert.equal(signal, controller.signal);
      controller.abort();
      return paths.get(path);
    },
  });
  await assert.rejects(host.run("tabs", controller.signal), { name: "AbortError" });
  assert.deepEqual(host.calls, []);
});
