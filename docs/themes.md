# Themes

A theme is a directory `themes/<name>/`, with a `theme.toml` (psboot's own format) or with a `theme` file (a BURG
theme, below), in psboot's directory (`psboot/` on the boot partition) or in `/usr/share/psboot/` of a plugin or of
psboot's image; `<name>` is one word that does not start with `@`. It is picked in Settings, in the Advanced menu, by
`psboot.theme=<name>` on the command line or in `config`, or else by its name in a file `theme` in psboot's directory
(`/etc/psboot/theme` in the image).

## Text mode

The menu is text where there is no screen for a picture (a serial console, no graphics driver) and with
`psboot.ui=text`. `psboot.text_theme=` says how it looks there: `systemd-boot` (default), the entries in the middle and
the countdown under a line, or `grub`, the entries in GRUB 2's frame with the keys under it. On a serial console the
lines and arrows are ASCII. A BURG theme draws the menu in text mode too, unless `psboot.text_theme=` is there.

## Pictures

psboot draws its boot menu from a tree of nodes, the built-in
[`theme.ui`](../crates/loader/psboot-ui/themes/default/theme.ui). A `theme.toml` alone changes the tree's variables;
[`themes/light/`](../themes/light/) is one. A `theme.ui` beside it adds to the tree or replaces parts of it;
[`themes/classic/`](../themes/classic/), psboot's first look, replaces all of it, and a copy of it is where a look of
your own starts. A tree without a `screen`, a `__menu__` in it or a `template_menuitem` is logged and left out: the
`theme.toml` alone is used.

`theme.toml` (colours `#rrggbb`, files in the theme's directory):

| Key | | Default | Variable |
|---|---|---|---|
| `[background]` `top`, `bottom` | the background, a gradient from top to bottom | `#2c313a`, `#0c0e11` | `bg_top`, `bg_bottom` |
| `color` | both ends; `top` and `bottom` win | | |
| `vignette` | the corners that much darker, 0 to 1 | 0.35 | `bg_vignette` |
| `image` | a PNG, SVG or ICNS covering the screen instead; not with a `theme.ui`, whose tree paints the background | | |
| `[colors]` `text`, `dim` | text, and the text that matters less | `#f3f5f8`, `#9aa3af` | `text`, `dim` |
| `selection`, `selection_alpha` | the picked entry's tile, ring or line, and how opaque it is, 0 to 1 | `#ffffff`, 0.13 | `selection`, `selection_alpha` |
| `[layout]` `selection` | `tile`, `ring` or `underline` | `tile` | `selection_style` |
| `icon` | the icons' size in pixels at 1080 lines, 48 to 320 | 156 | `icon_size` |
| `title` | `true`: the menu's title over the entries | `false` | `show_title` (`yes`, `no`) |
| `[fonts]` `regular`, `bold` | TTF or OTF files in place of psboot's Inter; `bold` is `regular` when not given | | `font` (`Theme`) |
| `[icons]` `packs` | the icon packs in `icons/` in psboot's directory, in order (`"a, b"`); without it all, by name | | |
| `[vars]` | variables of the tree, `name = "value"` | | |
| `[theme]` `tree` | the tree file, in place of `theme.ui` | `theme.ui` | |
| `format` | 1; with another the tree is not read | 1 | |

An entry's icon is its file system's own, else, for the first of its ids (`fedora`, `windows`, `network`, `power`
…) that has one, the theme's `icons/<id>.svg` or `.png`, a pack's or psboot's own, else the one its system gives.
Of the entry's disk a PNG or ICNS is taken at most 1024 px a side, and an SVG as the PNG a child process (in
psboot-stub's menu another core, on arm64 nothing) draws of it in 2 s (3 s for all of them) and 256 MiB at most. The
built-in tree's other variables, for `[vars]`: `accent` (`#5aa0ff`) and `ring`, the countdown's ring and the
installer bar; `ring_track`, their track; `tile_top`, `tile_bottom`, `tile_stroke`, `tile_shadow`, the picked entry's
tile and the bar's card; `hover`, what is under the pointer; `button`, the start button.

`theme.ui` is read after the built-in tree, in BURG's syntax: nodes `name { key = value … }`, a comment from `#` to
the end of the line, so a value with `#`, spaces, commas, brackets or `${…}` is quoted. At the top of the file:

| | |
|---|---|
| `name { … }` | replaces the built-in node of that name; `classic` replaces `screen`, `class` and the four templates, and keeps the built-in `list` and `steps` |
| `+name { … }` | adds to it: a key given again gets the new value; inside, `+name { … }` goes into the first child of that name, `-name { … }` empties it first, and a plain `name { … }` is a new child |
| `vars { … }` | adds to the variables, which `"${name}"` in any value is replaced by; theme.toml's win over theme.ui's, theme.ui's over the built-in's, and a value sees the variables before it |
| `include "x.ui"` | that file, from the including file's directory; `-include` when it may be missing |
| `scale = 2` | screen pixels for a theme pixel, 0.1 to 16; without it the screen's height / 1080, or its width / 960 when that is less |

Sizes are theme pixels: the screen is 1080 high and as wide as its shape (1920 at 16:9), scaled to its own pixels;
a portrait one is 960 wide and as high as its shape.
`24.5` is rounded, `50%` is of the parent's room, `3c` is character cells of 8×16, and `"${icon_size}*1.5"` a size
times a number. Colours: `#rgb`, `#rrggbb`, `#rrggbbaa`, BURG's 16 names (`black` … `white`), `none`, and
`"alpha(${text}, 0.5)"` (its alpha times the number, which may be `a*b`).

The nodes are `screen`, `panel`, `grid` (below), `text`, `image`, `progressbar` and `circular_progress`; any other
name draws nothing. `class { rows { … } }` holds keys that a node with `class = rows` takes when it has none of its
own, and `class { text { … } }` those of every `text`, and so for each node by its name. Their keys:

| Key | |
|---|---|
| `attach_left`, `attach_right`, `attach_top`, `attach_bottom` | where in its parent, out of the flow; left and right both give its width, top and bottom its height |
| `attach_hcenter`, `attach_vcenter` | that far from the middle |
| `width`, `height`, `min_width`, `max_width`, `min_height`, `max_height` | its size; without one, that of what is in it |
| `direction` | how its children flow: `top_to_bottom` (default), `bottom_to_top`, `left_to_right`, `right_to_left` |
| `space` | between two children |
| `extend` | a child takes the room left in the flow, shared with the others that do |
| `shrink` | a child gives up what the flow has too little room for, as much as the others that do |
| `halign`, `valign` | `left`, `center`, `right`, and `top`, `center`, `bottom`, in its parent; without them stretched across the flow. On a panel also where its flow goes in the room left, which `justify` (`start`, `center`, `end`) says alone |
| `padding_left` … `padding_bottom`, `padding_size` | room outside its fill and line |
| `margin_left` … `margin_bottom`, `margin_size` | room inside them, round its children |
| `fill` | screen, panel: a colour, `"linear(180, c1, c2[, c3])"` (degrees as CSS: 180 is downwards) or `"radial(c1, c2)"` (from the middle to the corners) |
| `vignette` | screen, panel: the corners of its fill that much darker, 0 to 1 |
| `radius` | panel, progressbar: its corners, a size or `full` |
| `stroke`, `stroke_width` | panel: a line of that colour inside its edge, that wide (0) |
| `shadow` | panel: `"x y blur spread colour"`, such as `"0 18 40 0 #00000066"` |
| `opacity` | it and what is in it, 0 to 1 |
| `text` | text: its text, when not bound |
| `font` | text: `"Inter 600 24"`, a family, a weight (1 to 1000, or `Regular`, `SemiBold`, `Bold` …; above 500 drawn SemiBold) and a size in theme pixels (16); a PF2 font of that name (as for BURG themes, below) where there is one, else Inter or theme.toml's fonts |
| `color` | text: without one it is not drawn but takes its room; progressbar: the part done; circular_progress: the part left |
| `align`, `wrap`, `ellipsis`, `tracking`, `transform` | text: `left`, `center` or `right`; rows at most (1 to 8, 1); `none`: not cut with `…`; theme pixels between letters; `upper` |
| `image` | image: one of psboot's pictures (below), else a file below `themes/` (`"mine/back.png"`, or `"$$/back.png"` from the tree file's directory; PNG, JPEG, TGA, SVG, ICNS) stretched to its box, or `,center`, `,tiling`, `,minfit`, `,maxfit` after its name |
| `tint`, `filter` | image: the colour of psboot's one-colour marks and pad buttons (theme.toml's `text`); `grey` |
| `track`, `moving` | progressbar: the colour of the rest; `yes`, a part going across |
| `style`, `track`, `stroke_width` | circular_progress: `arc`, a ring with the countdown's part left from the top clockwise; its track; its width (4) |

Each key may be given for a state, `key@selected = value`: `off` (a corner tool not connected, an entry not to be had),
`focus` (a button of the theme's that has the focus), `selected` (the picked entry and all in it), `hover` (under the
pointer), `warn` (an entry not to be trusted). Of those that hold, the first in this order wins, else the plain `key`.

| `image =` | |
|---|---|
| `@entry` | the entry's or corner tool's icon, else its letter tile |
| `@letter` | the entry's first letter on its system's colour |
| `@warning` | the mark on an entry not to be trusted |
| `@icon/<id>` | an icon by id, found as an entry's is |
| `@pad/<button>` | a pad's button by its profile's name (`cross`, `a`, `menu` …): its shape, else its name on a pill |

psboot's pictures are square, as big as the smaller side of their box (64 without a size), in its middle; a pad's
button is as high as its box.

`when = "a|!b|name=value"` shows a node only while one of its terms (16 at most) holds, `!` for not; one that is not
shown takes no room. A name psboot does not know is false, and logged.

| Term | Holds |
|---|---|
| `item.selected`, `item.warn` | in the picked entry; in an entry not to be trusted |
| `item.more` | in an entry with other versions to pick from |
| `countdown` | the countdown runs, or the menu ends with a line to say |
| `bar`, `bar.moving` | the installer bar shows; it has no part to show |
| `menu.back` | a menu to go back from, without a bar |
| `notes`, `tools`, `pad` | there are notes; corner tools; a game pad |
| `picked.rows` | the picked entry's root goes in rows under its name |
| `detail.rows=N` | the most rows any entry's root takes there, 0 to 3 |
| `name=value` | a variable has that value (`selection_style=ring`) |

`bind = …` gives a text its text, and a progressbar or circular_progress its part: `menu.title`; `picked.title`,
`picked.root` (the picked entry's name and root); `countdown.seconds` (`5`), `countdown.text` (`Booting the
highlighted entry in 5 s.`, or `Opening Advanced` as the menu ends), `countdown.part`; `bar.step`,
`bar.says`, `bar.part` (the installer bar's).

psboot's places, by `id` in `screen`:

| Id | |
|---|---|
| `__menu__` | the entries, `template_menuitem` for each; required |
| `__tools__` | the corner tools (Wi-Fi, Bluetooth …), which only show their states, `template_toolitem` for each; without either they are notes |
| `__notes__` | the notes, `template_note` for each; up to 4 places |
| `__hints__` | the key hints, `template_hint` for each |
| `__title__` | the menu's title: a text with `bind = menu.title` |
| `__timeout__` | the countdown, drawn again alone each second and left out when none runs; inside `template_menuitem` on the picked entry only |
| `__bar__` | the installer bar, drawn again alone as it moves |
| `__warn__` | inside `template_menuitem`: the mark on an entry not to be trusted; an image without an `image` shows `@warning` |
| `__more__` | inside `template_menuitem`: an image psboot draws in its `tint`: a chevron down, or three dots where the entries take more than one row and Down goes to the next; a click on it opens the versions |
| `__detail__` | nothing of psboot's: the built-in tree's name for the picked entry in full |

`__title__`, `__notes__`, `__hints__`, `__timeout__` or `__bar__` that a `screen` lacks, and `__warn__` that
`template_menuitem` lacks, come from the built-in tree's `places`, attached to the screen's edges, and the log says
so. A template's nodes are copied for each thing; a node's `parameters = "title=name.text:root=root.text"` sends a
parameter to a key of a node below it by its `id`, and one it does not list is a key of its own.

| Template | Parameters |
|---|---|
| `template_menuitem`, `template_toolitem` | `title`; `root`, where an entry is, a tool's state; `class`, the entry's system, when `class` has a node of that name |
| `template_note` | `text` |
| `template_hint` | `button` (`@pad/<button>`, empty without a pad), `key`, `what` |

`grid { id = __menu__ … }` puts the entries in rows of cells, as many across as fit, and Up and Down go by place:

| Key | | Default |
|---|---|---|
| `cell_width`, `cell_height` | a cell | the first entry's size |
| `space` | between two cells of a row | 0 |
| `shrink` | sizes tried, largest first, until all rows fit: `"1 0.85 0.7"`, each 0.1 to 1, 8 at most | `1` |
| `place` | where the rows go in the room, 0 (top) to 1 | 0.5 |
| `rows_align` | `left`, `center`, `right` | `center` |
| `max_rows` | rows shown, the others scrolled to | 64 |

For example `themes/blue/` with an empty `theme.toml` and this `theme.ui` puts the picked entry on a blue tile: the
first `+panel` is the entry, the second its tile (the built-in's first `panel` in it, shown with `selection = tile`).

```
+template_menuitem {
  +panel {
    +panel {
      radius = 12
      fill@selected = "linear(180, #3d7bffd9, #1d4fc4d9)"
      stroke@selected = "#9cc2ff"
      stroke_width = 2
      shadow@selected = "0 10 30 0 #1d4fc480"
    }
  }
}
```

Every menu but the boot menu (Advanced, Wi-Fi, a folder, the installer's) is a list, drawn from the node `list`: its
own `screen` and `template_menuitem`, with the root's other templates, `class` and `vars`. A `theme.ui` without a
`list` gets the built-in one with its own variables (`list_width`, `list_fill`, `list_stroke`, `list_pick` and
`list_pick_stroke`, the picked row's, `list_scroll`); `-list { }` leaves it out, and those menus look as the boot menu.
In it:

| | |
|---|---|
| parameters of `template_menuitem` | also `value`, short, for the end of the row; `section`, the heading the row is under; `mark1`, `mark2`, pictures for the end of the row (a lock, a signal), the last of them always `mark2` |
| `picked.root` | what more there is to say of the picked row: the rows do not have to |
| `menu.about` | what a question destroys, or what a choice is for: a text under the title, with `when = menu.about`; without one it is among the notes |
| `image =` | `@glyph`, the entry's icon without its disc, in `tint` where it has one colour; `@mark/<id>`, that of an icon by id |
| `when =` | `item.value`, `item.mark`; `item.section`, it begins a section; `item.on`, it is the one in use; `list.icons`, `list.on`, any row has an icon, is in use |
| `__scroll__` | a panel beside `__menu__` (one that is a column), whose one child is as high of it as the part of the list that shows |

A menu that is one of several steps (the installer's) is drawn from the node `steps`, which has a `list`'s parts, and
the steps beside them; a `theme.ui` without it gets the built-in one with its own variables (`steps_rail`, `steps_line`,
`steps_mark`, `steps_mark_text`, `steps_later`, `steps_part`, `steps_part_new`, `steps_part_free`). `-steps { }` leaves
it out: those menus are then lists whose title says which step it is. In it:

| | |
|---|---|
| `__steps__`, `template_step` | a panel for the steps; parameters `n`, `name`, `value` (what was chosen in it), states `@focus`, the step it is in, and `@off`, a later one; `when = step.done`, `step.value` |
| `steps.title` | what they are the steps of |
| `__tiles__`, `template_tile` | a grid in place of `__menu__`, for a step whose entries are tiles: `when = steps.tiles` |
| `when = item.drive` | it begins a drive's entries: `drive`, `drive_value`, parameters of `template_menuitem`, its name and size |
| `__parts__`, `template_part`; `__legend__`, `template_legend` | in such an entry, the drive's partitions, as wide as their share, and the names of the large ones (parameter `text`); `@focus`, one the install makes, `@off`, free space |
| `when = item.picks`, `__less__`, `__next__` | Left and Right change the entry's value: places a click does it on |
| `template_hint` | the keys' hints, `@focus` the one that goes on |
| `when = steps.done` | all are done |

psboot's other screens are drawn from the tree too; a `theme.ui` without these nodes gets the built-in ones with its
own variables:

| Screen | Nodes (template parameters) | Places | `bind` | `when` |
|---|---|---|---|---|
| question, message | `ask`; `template_choice` (`button`, `key`, `what`), the picked answer `selected`, the one under the pointer `hover`, all `warn` when it warns | `__choices__`, `__hints__` | `ask.title`, `ask.text` | `ask.warn`, `ask.text`, `answer`, `pad` |
| typed line, passphrase | `dialog_line`, or `dialog_password` for a passphrase; `template_key` (`label`, `button`), the picked key `focus`, Shift held `pressed` | `__field__`, `__caps__` (Caps Lock's mark), `__osk__` (the keys; `cell`, `space`), `__hints__` | `prompt.title`, `prompt.label`, `prompt.note`, `field.before`, `field.after` (before and after the caret) | `secret`, `caps`, `osk`, `pad` |
| command line, text pages, entry editor | none: a sheet in `text`, `dim`, `accent` and the `sheet_*` variables, hints as `template_hint`, the prompt's keys and `__caps__` | | | |

The question's variables: `ask_card`, `ask_stroke`, `ask_choice`, `ask_choice_hover`, `ask_pick`, `ask_pick_text`. The
typed line's: `prompt_card`, `prompt_stroke`, `prompt_shadow`, `prompt_field`, `prompt_caret`, `prompt_caps`, and its
keys' `key`, `key_held`, `key_focus`, `key_focus_text`. The sheet's: `sheet_fill`, `sheet_stroke`,
`sheet_stroke_width`, `sheet_shadow`, `sheet_radius`, `sheet_padding`, `sheet_title_font`, `sheet_text_font` and
`sheet_field_font` (44 at most), `sheet_head_font` (30 at most), `sheet_line` (a row's height, at least 1.2 times the
text's), `sheet_field`, `sheet_field_stroke`, `sheet_focus`, `sheet_caret`, `sheet_rule`, `sheet_track`, `sheet_mark`.

Nothing in a theme is run: `when`, `bind` and BURG's commands map to fixed tables, and values are read only as
sizes, colours and names. Its files are read only from below `themes/` (and `fonts/` beside it), through no link and
up to fixed sizes; an icon pack's picture may be a link to another one below `icons/`. Of a passphrase a theme only
gets its length, as dots in `field.before` and `field.after`, until who types it shows it (Tab, a pad's Select, Show
on the on-screen keyboard). Text mode without a BURG theme and the boot logo are psboot's own.

A BURG `themes/` tree copied as it is into `themes/` in psboot's directory works with no conversion: a theme directory
with a `theme` file and no `theme.toml` is read as BURG's own format, includes and pictures (PNG, JPEG, TGA) from anywhere
below `themes/`, and draws the boot menu, its entries as the theme's items and the corner's tools as notes, at 1080 lines
and scaled up beyond, and in text mode in character cells. psboot's messages, questions, typed lines, passphrases
(as `*` until shown) and entry editor show in its `dialog_*` boxes and a submenu in its `template_submenu` popup; Tab moves the
focus between its anchors to its buttons. psboot's keys, hints and on-screen keyboard stay psboot's, and the help
page, the dialogs in text mode and whatever the theme has no part for are psboot's own screens in its background and
text colour. Its PF2 fonts are read from `fonts/` beside `themes/` in psboot's directory (as in BURG's own directory),
from `themes/fonts/` and from the theme's own directory; a font it names that is not there is psboot's Inter. Its commands and keys map to psboot's own actions by
a fixed table; nothing in a theme is run.

Such a theme has one text an item, so psboot adds what else there is to say: a list's rows get their value after the
name and `*` before the one in use, an entry with other versions the mark of `__more__` on its corner (`>` after its name in text
mode), and a line low on the screen says all there is of the picked one and the key for its versions.

[Settings](options.md#settings) in the Advanced menu has Theme: Default (psboot's own look), each theme installed by its directory name, and
text mode as systemd-boot's or GRUB 2's menu. The one picked is used at once and saved in `config` (`psboot.theme=`, or
`psboot.ui=text` and `psboot.text_theme=`, which a theme picked after it takes out), no other word written, where
the command line's `save` could write it; under Secure Boot or with `editor no` it is for this boot only. A BURG
theme's key for its theme chooser (`select_menu`, `t` in BURG's hot keys) opens the same list.
