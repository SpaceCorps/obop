// The graph view's chart is as high as the window leaves room for (U121).
import { describe, expect, it } from "vite-plus/test";
import { graphHeight } from "./GraphView.tsx";

describe("the height of the graph view's chart", () => {
  it("is 60% of the window, between 240 and 560 px", () => {
    expect(graphHeight(1080)).toBe(560);
    expect(graphHeight(800)).toBe(480);
    expect(graphHeight(300)).toBe(240);
  });
});
