// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { z } from "zod";

export const SLIDE_TRANSITION_TYPES = [
  "none",
  "fade",
  "push",
  "wipe",
  "zoom",
  "pan",
  "morph",
] as const;

export type SlideTransitionType = (typeof SLIDE_TRANSITION_TYPES)[number];

export const SLIDE_TRANSITION_DIRECTIONS = [
  "left",
  "right",
  "up",
  "down",
] as const;

export type SlideTransitionDirection =
  (typeof SLIDE_TRANSITION_DIRECTIONS)[number];

export const SlideTransitionTypeSchema = z.enum(SLIDE_TRANSITION_TYPES);
export const SlideTransitionDirectionSchema = z.enum(
  SLIDE_TRANSITION_DIRECTIONS,
);

export const SlideTransitionSchema = z.object({
  type: SlideTransitionTypeSchema,
  durationMs: z.number().finite().min(0).max(5000),
  direction: SlideTransitionDirectionSchema.optional(),
});

export type SlideTransition = z.infer<typeof SlideTransitionSchema>;

export const DEFAULT_SLIDE_TRANSITION: SlideTransition = {
  type: "none",
  durationMs: 400,
};

export function normalizeSlideTransition(
  value: unknown,
): SlideTransition | undefined {
  const parsed = SlideTransitionSchema.safeParse(value);
  if (!parsed.success) return undefined;
  return {
    type: parsed.data.type,
    durationMs: Math.round(parsed.data.durationMs),
    ...(parsed.data.direction ? { direction: parsed.data.direction } : {}),
  };
}

export const DECK_ROLES = [
  "master-backdrop",
  "master-chrome",
  "slide-number",
] as const;

export type DeckRole = (typeof DECK_ROLES)[number];

export const DeckRoleSchema = z.enum(DECK_ROLES);

export function normalizeDeckRole(value: unknown): DeckRole | undefined {
  const parsed = DeckRoleSchema.safeParse(value);
  return parsed.success ? parsed.data : undefined;
}

export const PresentationDeckAspectRatioSchema = z.enum([
  "16:9",
  "4:3",
  "custom",
]);

export type PresentationDeckAspectRatio = z.infer<
  typeof PresentationDeckAspectRatioSchema
>;

export const PresentationDeckThemeSchema = z.object({
  primaryColor: z.string().min(1).optional(),
  accentColor: z.string().min(1).optional(),
  backgroundColor: z.string().min(1).optional(),
  textColor: z.string().min(1).optional(),
  headingFont: z.string().min(1).optional(),
  bodyFont: z.string().min(1).optional(),
});

export type PresentationDeckTheme = z.infer<typeof PresentationDeckThemeSchema>;

export const PresentationDeckMetaSchema = z.object({
  templateId: z.string().min(1).optional(),
  templateVersion: z.string().min(1).optional(),
  aspectRatio: PresentationDeckAspectRatioSchema.optional(),
  slideSize: z
    .object({
      width: z.number().finite().positive(),
      height: z.number().finite().positive(),
    })
    .optional(),
  theme: PresentationDeckThemeSchema.optional(),
  defaultTransition: SlideTransitionSchema.optional(),
});

export type PresentationDeckMeta = z.infer<typeof PresentationDeckMetaSchema>;

export function normalizePresentationDeckMeta(
  value: unknown,
): PresentationDeckMeta | undefined {
  const parsed = PresentationDeckMetaSchema.safeParse(value);
  return parsed.success ? parsed.data : undefined;
}
