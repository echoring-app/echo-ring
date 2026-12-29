# Icon pack

How `assets/icons.pack` is made, and how Echo Ring draws it. The pack holds 5,369 icons that people can pick:
80 drawings of our own, game-icons.net, Fluent Emoji and OpenMoji (see [ICON_CREDITS.md](../../assets/ICON_CREDITS.md)).

The build scripts are `pack2.js`, `concepts.js`, `concepts2.js` and `concepts3.js`. They run with Node.js, `sharp` and
`@resvg/resvg-js`, and expect the downloaded icon sets in the folders named at the top of `pack2.js`.
`tools/build-icons.ps1` made the first, smaller pack (format version 1).

## Format, version 2 (little endian)

`ERIP`, u32 version = 2, u32 count. Then per icon: id, category, words (each u16 length + UTF-8), u8 colour,
u32 length, PNG.

- Colour 255: a full-colour PNG, drawn as it is.
- Colour 0 to 8: a 56 px greyscale PNG used as a mask (white = glyph), drawn on a tile.
- An empty category: a valid id that the picker and the search leave out. These are older icons whose art was
  replaced; sounds that use them keep working.
- Ids start with `er:` (our own), `gi:` (game-icons.net) or `om:` (emoji; the ids stayed the same where the art
  is now from Fluent Emoji).

## Tile, in a 512 unit square

1. Rounded rectangle 8,8 to 504,504, radius 120. Radial gradient from DARK to DEEP, centre 50 % / 15 %, radius 105 % of the box.
2. Inner line: rectangle 14,14 to 498,498, radius 114, 12 wide, MID at 45 % opacity.
3. Glyph: mask scaled to 76.2 % of the tile, centred, filled with a vertical gradient from LIGHT (top) to MID (bottom).

| # | LIGHT | MID | DARK | DEEP |
|---|---|---|---|---|
| 0 gold | ffe9a3 | f2a71b | 8a5a12 | 33200a |
| 1 red | ffc9bd | ff5340 | 8a2320 | 330c10 |
| 2 cyan | d2fbff | 38c6e8 | 155f7d | 07222f |
| 3 green | dcffc4 | 5fcf52 | 256b35 | 0b2615 |
| 4 purple | f0d9ff | b277ff | 53309a | 1d1040 |
| 5 orange | ffe0b8 | ff8a2b | 92440f | 351706 |
| 6 steel | ffffff | a9bccd | 48596b | 18212b |
| 7 pink | ffe0f1 | ff6db5 | 8f2a66 | 330d26 |
| 8 blue | dfe6ff | 7d97ff | 34459c | 121a45 |

## Categories, in picker order

Popular games, Streaming & pop culture, Weapons & armour, Explosions & fire, Danger & combat, Magic & monsters,
Loot & rewards, Health & food, Tech & weather, People & places, More game icons, Smileys, People & gestures, Games,
Activities, Animals & nature, Food & drink, Travel & places, Objects, Symbols, Flags.
