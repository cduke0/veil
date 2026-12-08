// Inline SVG icons (currentColor, 20px grid).

import type { JSX } from "preact";
import { useId } from "preact/hooks";

type P = { size?: number };

const svg = (size: number, children: JSX.Element | JSX.Element[]) => (
  <svg
    width={size}
    height={size}
    viewBox="0 0 20 20"
    fill="none"
    stroke="currentColor"
    stroke-width="1.7"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    {children}
  </svg>
);

// The Veil mark: an eye whose upper-right corner dissolves into pixels, filled
// with currentColor (app/src-tauri/icons/source/veil-mono.svg). On a 16 px icon
// each loose pixel is one screen pixel.
const EYE_BAND =
  "M64 512A473.6 473.6 0 0 1 960 512A473.6 473.6 0 0 1 64 512ZM202.4 512A345.6 345.6 0 0 1 821.6 512A345.6 345.6 0 0 1 202.4 512Z";
const EYE_KEEP = "M0 0H320V64H384V128H448V192H512V256H576V320H640V384H704V448H768V512H832V576H896V640H960V704H1024V1024H0Z";
const EYE_CELLS = (
  [[8, 3], [9, 3], [9, 4], [10, 4], [11, 2], [11, 5], [12, 3], [13, 7], [13, 8], [14, 4], [14, 5], [14, 8], [15, 6]] as const
)
  .map(([x, y]) => `M${x * 64} ${y * 64}h64v64h-64Z`)
  .join("");

const eye = (size: number, alert: boolean) => {
  const id = useId();
  return (
    <svg width={size} height={size} viewBox="0 0 1024 1024" fill="currentColor" aria-hidden="true">
      <clipPath id={id}>
        <path d={EYE_KEEP} />
      </clipPath>
      <g clip-path={`url(#${id})`}>
        <path d={EYE_BAND} fill-rule="evenodd" />
        {alert ? (
          <>
            <rect x="464" y="360" width="96" height="184" rx="48" />
            <circle cx="512" cy="624" r="44" />
          </>
        ) : (
          <circle cx="512" cy="512" r="128" />
        )}
      </g>
      <path d={EYE_CELLS} />
    </svg>
  );
};

/** Veil's eye: protected, or a report from Veil. */
export const VeilIcon = ({ size = 16 }: P) => eye(size, false);

/** Veil's eye with an alert sign for its pupil: not protected, or panic. */
export const VeilAlertIcon = ({ size = 16 }: P) => eye(size, true);

export const ShieldAlertIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="s" d="M10 2.5 4 4.8v4.6c0 3.7 2.5 6.6 6 8.1 3.5-1.5 6-4.4 6-8.1V4.8L10 2.5Z" />,
    <path key="l" d="M10 7v3.4" />,
    <path key="d" d="M10 13.2h.01" />,
  ]);

export const PanicIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="e" d="M3 3l14 14" />,
    <path key="a" d="M8.2 5.3A8 8 0 0 1 10 5c4.2 0 6.8 3.4 7.6 5-.4.8-1.2 2-2.4 3" />,
    <path key="b" d="M12.3 14.6A7.4 7.4 0 0 1 10 15c-4.2 0-6.8-3.4-7.6-5 .5-1 1.6-2.6 3.3-3.8" />,
  ]);

export const PauseIcon = ({ size = 16 }: P) =>
  svg(size, [<rect key="a" x="5.5" y="4.5" width="3" height="11" rx="1" />, <rect key="b" x="11.5" y="4.5" width="3" height="11" rx="1" />]);

export const PickIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="a" d="M4 4l4.6 11 1.6-4.4L14.6 9 4 4Z" />,
    <path key="b" d="m11 11 4.5 4.5" />,
  ]);

export const OpenIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="a" d="M11.5 3.5h5v5" />,
    <path key="b" d="M16.5 3.5 9.5 10.5" />,
    <path key="c" d="M14.5 11.5v4a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1h4" />,
  ]);

export const ShieldOffIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="s" d="M6.2 3.8 10 2.5l6 2.3v4.6c0 1.3-.3 2.5-.9 3.6" />,
    <path key="b" d="M13.6 15.2A10 10 0 0 1 10 17.5c-3.5-1.5-6-4.4-6-8.1V5" />,
    <path key="x" d="M3 3l14 14" />,
  ]);

export const SpotlightIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="a" d="M3.5 7V5a1.5 1.5 0 0 1 1.5-1.5h2" />,
    <path key="b" d="M13 3.5h2A1.5 1.5 0 0 1 16.5 5v2" />,
    <path key="c" d="M16.5 13v2a1.5 1.5 0 0 1-1.5 1.5h-2" />,
    <path key="d" d="M7 16.5H5A1.5 1.5 0 0 1 3.5 15v-2" />,
    <circle key="e" cx="10" cy="10" r="2.6" />,
  ]);

export const RevealIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="a" d="M3.5 7V5a1.5 1.5 0 0 1 1.5-1.5h2" />,
    <path key="b" d="M13 3.5h2A1.5 1.5 0 0 1 16.5 5v2" />,
    <path key="c" d="M16.5 13v2a1.5 1.5 0 0 1-1.5 1.5h-2" />,
    <path key="d" d="M7 16.5H5A1.5 1.5 0 0 1 3.5 15v-2" />,
    <path key="e" d="M6 10c.7-1.2 2-2.5 4-2.5s3.3 1.3 4 2.5c-.7 1.2-2 2.5-4 2.5S6.7 11.2 6 10Z" />,
  ]);

export const EyeIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="a" d="M2.4 10c.8-1.6 3.4-5 7.6-5s6.8 3.4 7.6 5c-.8 1.6-3.4 5-7.6 5s-6.8-3.4-7.6-5Z" />,
    <circle key="b" cx="10" cy="10" r="2.4" />,
  ]);

export const EyeOffIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="e" d="M3 3l14 14" />,
    <path key="a" d="M8.2 5.3A8 8 0 0 1 10 5c4.2 0 6.8 3.4 7.6 5-.4.8-1.2 2-2.4 3" />,
    <path key="b" d="M12.3 14.6A7.4 7.4 0 0 1 10 15c-4.2 0-6.8-3.4-7.6-5 .5-1 1.6-2.6 3.3-3.8" />,
  ]);

export const ShieldQuestionIcon = ({ size = 16 }: P) =>
  svg(size, [
    <path key="s" d="M10 2.5 4 4.8v4.6c0 3.7 2.5 6.6 6 8.1 3.5-1.5 6-4.4 6-8.1V4.8L10 2.5Z" />,
    <path key="q" d="M8.3 8.2a1.8 1.8 0 0 1 3.5.6c0 1.2-1.8 1.6-1.8 2.6" />,
    <path key="d" d="M10 13.6h.01" />,
  ]);
