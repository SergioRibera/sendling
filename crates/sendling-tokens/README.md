# sendling-tokens

Sendling's design tokens as Rust constants: colours, light and dark
themes, spacing, type and motion. Generated at build time from
`tokens.json` (DTCG format), the same file the website and design files
read.

```rust
use sendling_tokens::{DARK, LIGHT, space};

let theme = if true { DARK } else { LIGHT };
assert_eq!(theme.accent.to_hex(), "#F2552C");
assert_eq!(space::S4, 16.0);
```

Use `Theme` for UI colours; the `color` primitives are for the few places
a role does not cover (the logo, illustrations).

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
