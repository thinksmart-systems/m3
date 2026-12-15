import { expect, open, test } from "nsh/test";

test("M3 shell renders 3 converged primary entries, honest empty state, and settings cleanly", async () => {
  const app = await open(".", { platform: "macos", width: 1380, height: 880 });
  const blob = app.texts().join("\n");
  expect(blob.length).toBeGreaterThan(0);
  expect(blob).not.toContain("worker panicked");

  // Converged 3-entry primary navigation (locale-safe for Zh & En hosts)
  expect(blob).toMatch(/今天|Today/);
  expect(blob).toMatch(/公司|Company/);
  expect(blob).toMatch(/组合与复盘|Portfolio & Review/);

  // Today daily review queue & honest NotStarted discovery state in empty workspace
  expect(blob).toMatch(/今天 · 日常复查队列|Today · Daily Review Queue/);
  expect(blob).toMatch(/尚未开始扫描|Not Scanned Yet/);
  expect(blob).toMatch(/核对依据|Compare Evidence/);

  // Settings shortcut accessible from shell chrome
  expect(blob).toContain("⌘,");
});

test("M3 shell switches primary views and opens Settings without crashing", async () => {
  const app = await open(".", { platform: "macos", width: 1380, height: 880 });

  // Dismiss the first-run onboarding modal when starting from a fresh M3_APP_SUPPORT_DIR
  const skipOnboarding = app
    .texts()
    .find((t) => t === "Skip for now" || t === "跳过，稍后在设置中配置");
  if (skipOnboarding) {
    await app.press(skipOnboarding);
  }

  for (const label of [/^公司$|^Company$/, /^组合与复盘$|^Portfolio & Review$/, /^今天$|^Today$/]) {
    const text = app.texts().find((t) => label.test(t));
    expect(text).toBeTruthy();
    if (text) {
      await app.press(text);
    }
    const afterSwitch = app.texts().join("\n");
    expect(afterSwitch.length).toBeGreaterThan(0);
    expect(afterSwitch).not.toContain("worker panicked");
  }

  // Open Settings (⌘,) and verify Settings is reachable without panic
  await app.press("⌘,");
  const settingsBlob = app.texts().join("\n");
  expect(settingsBlob).not.toContain("worker panicked");
  expect(settingsBlob).toMatch(/设置|Settings/);
});
