import assert from "node:assert/strict";
import test from "node:test";
import { status } from "./main.ts";

test("scaffold explicitly reports non-serving status", () => {
  assert.match(status(), /no network service running/);
});
