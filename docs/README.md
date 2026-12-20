<p align="center">
  <img src="static/img/proscenio-glyph.svg" alt="proscenio" width="160">
</p>

The documentation site for proscenio, a desktop shell for Hyprland written in Rust with GTK 4.
Published at **https://the1fest.github.io/proscenio/**.

## Layout

| Path | Holds |
|---|---|
| `content/docs/` | The written pages, as CommonMark with TOML front matter |
| `content/_index.md` | The landing page's feature cards |
| `config.toml` | The site settings, the rail's groups, the order of the pages and their icons |
| `templates/` | The page layouts |
| `static/css/site.css`, `static/js/site.js` | The theme, the rail and the search |
| `static/img/` | The logo and the screenshots |

## Running it

The site is built with [Zola](https://www.getzola.org/) 0.23.

```bash
zola serve
```

`zola build` produces the static site in `public/`, and `zola check --skip-external-links` checks it
without writing it.

## Writing a page

Pages are CommonMark with front matter for the title and the description:

```markdown
+++
title = "The sidebar"
description = "The panel on the right edge of the screen."
+++
```

Add a new page to its group in `config.toml`, with a Material Symbols icon name; the rail, the group
page and the icon font are built from that list.

Links between pages go through Zola's `@/` paths, so a link to a missing page or heading fails the
build:

```markdown
See [The sidebar](@/docs/sidebar.md) and [IPC targets](@/docs/ipc.md#targets).
```

A note or a warning is a component:

```markdown
{% <admonition kind="note"> %}
The text of the note.
{% </admonition> %}
```

A page describes proscenio as it is: what the user sees, the setting that changes it, and how it
works, checked against the source. Name the config key in `~/.config/proscenio/config.toml` where a
behavior is configurable.

## Deploying

`.github/workflows/docs.yml` builds this folder and publishes it through GitHub Pages on every push
to `main` that touches `docs/`. Set **Settings → Pages → Source** to *GitHub Actions* once.
