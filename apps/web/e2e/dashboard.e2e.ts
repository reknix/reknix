import { expect, test } from "@playwright/test";

// Only reads: CI checks the event counts of the games it made.
test("sign in, look at every page, sign out", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (event) => {
      console.error(`CSP blocked ${event.violatedDirective}: ${event.blockedURI}`);
    });
  });
  const key = page.getByLabel("Admin key");
  const signIn = async (value: string) => {
    await key.fill(value);
    await page.getByRole("button", { name: "Open" }).click();
  };

  await page.goto("/");
  await signIn("wrong");
  await expect(page.getByRole("alert")).toHaveText("The server did not accept this key.");
  // The browser reports the refused request itself. Nothing else may be there.
  expect(errors.filter((text) => !text.includes("status of 401"))).toEqual([]);
  errors.length = 0;

  await signIn("read");
  await expect(page.getByText("Active today")).toBeVisible();
  // The address now names the game.
  await expect(page).toHaveURL(/[?&]game=/);

  const pages = page.getByRole("navigation", { name: "Pages" });
  await pages.getByRole("link", { name: "Events" }).click();
  await expect(page.getByRole("heading", { name: "Event types" })).toBeVisible();
  await pages.getByRole("link", { name: "Games and keys" }).click();
  await expect(page.getByLabel("Add a game")).toBeVisible();

  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(key).toBeVisible();
  await expect(pages).toHaveCount(0);
  expect(errors).toEqual([]);
});
