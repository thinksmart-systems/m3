import { expect, open, test } from "nsh/test";

test("M3 shell renders cleanly in an isolated fresh workspace", async () => {
  const app = await open(".", { platform: "macos", width: 1380, height: 880 });
  const blob = app.texts().join("\n");
  expect(blob.length).toBeGreaterThan(0);
  expect(blob).toContain("M3");
  expect(blob).not.toContain("worker panicked");
});
