// `App.css`'s `--ease-out` and `--ease-panel`, for `motion`, which takes curves as numbers.
export const EASE_OUT = [0.22, 1, 0.36, 1] as const;
// `.player-rail`'s padding transition, so the queue and the island move as one.
export const PANEL_TRANSITION = { duration: 0.3, ease: [0.215, 0.61, 0.355, 1] } as const;
