# stained

Run agents vs themselves:

```sh
# One game with all moves printed.
cargo run --example autoplay

# Many games with stats summary.
cargo run --release --example autoplay -- -q --repeats 100

# Compare specific AI tiers across 4 players.
cargo run --release --example autoplay -- -q --players 4 --repeats 200 --ai-levels 0,1,2,3
```

AI tiers (`--ai-levels`):
- `0`: Random
- `1`: Greedy (immediate score)
- `2`: Heuristic (cell freedom, objective potential, and tool evaluation)
- `3`: Rollout (Common-Random-Number Monte Carlo rollouts to game end)
