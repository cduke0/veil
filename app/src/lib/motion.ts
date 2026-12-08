// Motion tokens. Transform and opacity only, so everything stays on the
// compositor at 60 fps. Reduced motion is handled globally by <MotionConfig>
// (transforms snap, opacity still fades) plus useReduceMotion() for loops.

import type { Transition } from "motion/react";

export const spring = {
  /** Nav highlight, toggles, segmented controls. */
  snappy: { type: "spring", stiffness: 560, damping: 40, mass: 0.7 } satisfies Transition,
  /** Page and step transitions. */
  page: { type: "spring", stiffness: 380, damping: 36, mass: 0.9 } satisfies Transition,
  /** Small pops: chips, badges. */
  pop: { type: "spring", stiffness: 520, damping: 30, mass: 0.6 } satisfies Transition,
  /** Number tickers. */
  ticker: { type: "spring", stiffness: 260, damping: 30, mass: 0.8 } satisfies Transition,
} as const;

export const ease = {
  out: [0.16, 1, 0.3, 1] as const,
  inOut: [0.65, 0, 0.35, 1] as const,
};

export const duration = {
  instant: 0.08,
  fast: 0.14,
  base: 0.22,
  slow: 0.36,
};

/** Fast fade used for exits: leaving should never hold anything up. */
export const fadeOut: Transition = { duration: duration.fast, ease: ease.out };

/** Staggered list entrance. */
export const listVariants = {
  hidden: {},
  show: { transition: { staggerChildren: 0.035, delayChildren: 0.02 } },
};

export const itemVariants = {
  hidden: { opacity: 0, y: 6 },
  show: { opacity: 1, y: 0, transition: spring.page },
};
