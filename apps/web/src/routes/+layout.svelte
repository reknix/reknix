<script lang="ts">
  import "../app.css";
  import { goto, invalidateAll } from "$app/navigation";
  import { navigating, page } from "$app/state";
  import { RANGES, change, readFilter } from "#lib/filter.ts";
  import { signIn, signOut } from "#lib/session.ts";

  let { data, children } = $props();
  let key = $state("");

  const pages = [
    { path: "/", name: "Players" },
    { path: "/events", name: "Events" },
    { path: "/keys", name: "Games and keys" },
  ];
  const filter = $derived(readFilter(page.url, data.games));
  const query = $derived(change(page.url, { type: null }));

  function open(event: SubmitEvent) {
    event.preventDefault();
    signIn(key);
    key = "";
    invalidateAll();
  }

  function leave() {
    signOut();
    // A new page, so a slow load cannot bring the numbers back.
    location.reload();
  }
</script>

<header>
  <h1>reknix</h1>
  {#if data.games}
    <nav aria-label="Pages">
      {#each pages as { path, name } (path)}
        <a href={path + query} aria-current={page.url.pathname === path ? "page" : undefined}>{name}</a>
      {/each}
    </nav>
    <button onclick={leave}>Sign out</button>
  {/if}
</header>

<main>
  {#if data.games}
    {#if (filter.game || filter.unknown) && page.url.pathname !== "/keys"}
      <div class="filter">
        <nav aria-label="Period">
          {#each RANGES as days (days)}
            <a href={change(page.url, { days })} aria-current={days === filter.days ? "true" : undefined}>
              {days} days
            </a>
          {/each}
        </nav>
        <select
          aria-label="Game"
          value={filter.game?.game_id ?? ""}
          onchange={(event) => goto(change(page.url, { game: event.currentTarget.value, type: null }))}
        >
          {#if filter.unknown}<option value="" disabled>Choose a game</option>{/if}
          {#each data.games as game (game.game_id)}
            <option value={game.game_id}>{game.name || game.game_id}</option>
          {/each}
        </select>
      </div>
    {/if}
    <!-- The old numbers stay, dimmed, until the new ones are here. -->
    <div class={["content", { busy: navigating.to }]} aria-busy={navigating.to !== null}>
      {#if filter.unknown && page.url.pathname !== "/keys"}
        <p class="error" role="alert">Unknown game. Choose one of your games.</p>
      {:else}
        {@render children()}
      {/if}
    </div>
  {:else}
    {#if data.problem}<p class="error" role="alert">{data.problem}</p>{/if}
    {#if data.signedIn}
      <button onclick={() => invalidateAll()}>Try again</button>
      <button onclick={leave}>Sign out</button>
    {:else}
      <form onsubmit={open}>
        <label for="key">Admin key</label>
        <p class="muted">
          The ADMIN_KEY of your server. It stays in this tab until you close it or sign out. Your password manager may
          also save it.
        </p>
        <input id="key" type="password" bind:value={key} autocomplete="current-password" required />
        <button>Open</button>
      </form>
    {/if}
  {/if}
</main>

<style>
  header,
  main {
    max-width: 72rem;
    margin: 0 auto;
    padding: 1rem;
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem 1.5rem;
    padding-bottom: 0;
  }

  nav {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
  }

  header button {
    margin-left: auto;
  }

  nav a {
    padding: 0.4rem 0.75rem;
    border-radius: 6px;
    color: var(--ink-2);
    text-decoration: none;
  }

  nav a:hover,
  nav a[aria-current] {
    background: var(--grid);
    color: var(--ink);
  }

  .filter {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 1rem;
    margin-bottom: 1rem;
  }

  .content {
    transition: opacity 0.15s;
  }

  .busy {
    opacity: 0.5;
  }

  form {
    display: grid;
    gap: 0.5rem;
    max-width: 24rem;
    margin: 10vh auto 0;
  }

  label {
    font-weight: 600;
  }

  @media (max-width: 40rem) {
    header button {
      order: -1;
    }

    header h1 {
      order: -2;
    }
  }
</style>
