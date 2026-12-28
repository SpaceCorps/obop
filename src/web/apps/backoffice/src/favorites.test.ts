// @vitest-environment jsdom
// Saved searches belong to the person who saved them (U110), and the sidebar and the palette link
// to them.
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import {
  loadFavorites,
  savedSearchLinks,
  saveFavorites,
  setFavoritesOwner,
  type Favorite,
} from "./favorites.ts";

const fav: Favorite = {
  id: "f1",
  name: "Klara by customer",
  view: "list",
  state: { facets: [], group: ["customer_id"] },
};

beforeEach(() => localStorage.clear());
afterEach(() => setFavoritesOwner(""));

describe("saved searches", () => {
  it("are one person's, not everybody's in the browser", () => {
    setFavoritesOwner("klara.brandt");
    saveFavorites("lead", [fav]);
    setFavoritesOwner("jonas.weber");
    expect(loadFavorites("lead")).toEqual([]);
    setFavoritesOwner("klara.brandt");
    expect(loadFavorites("lead")).toEqual([fav]);
  });

  it("saved before they had a person move once to the one signed in", () => {
    saveFavorites("lead", [fav]);
    setFavoritesOwner("klara.brandt");
    expect(loadFavorites("lead")).toEqual([fav]);
    setFavoritesOwner("jonas.weber");
    expect(loadFavorites("lead")).toEqual([]);
  });

  it("have a link each", () => {
    setFavoritesOwner("klara.brandt");
    saveFavorites("lead", [fav]);
    expect(savedSearchLinks("crm", "lead")).toEqual([
      {
        key: "f1",
        name: "Klara by customer",
        href: `#/crm/lead?view=list&st=${encodeURIComponent('{"g":["customer_id"]}')}`,
      },
    ]);
  });
});
