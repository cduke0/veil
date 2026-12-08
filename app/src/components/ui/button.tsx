import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { cn } from "@/lib/cn";
import { Spinner } from "./feedback";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "danger-soft" | "outline";
export type ButtonSize = "sm" | "md" | "lg" | "icon" | "icon-sm";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: ReactNode;
  /** Trailing icon (chevrons, arrows). */
  iconEnd?: ReactNode;
  loading?: boolean;
}

const VARIANTS: Record<ButtonVariant, string> = {
  primary: "bg-accent-fill text-on-accent shadow-button hover:bg-accent-fill-hover",
  secondary: "bg-surface-2 text-fg border border-line shadow-button hover:bg-surface-3",
  outline: "text-fg border border-line-strong hover:bg-surface-2",
  ghost: "text-fg-2 hover:bg-surface-2 hover:text-fg",
  danger: "bg-danger-fill text-white shadow-button hover:bg-danger-fill-hover",
  "danger-soft": "bg-danger-soft text-danger hover:bg-danger-fill hover:text-white",
};

const SIZES: Record<ButtonSize, string> = {
  sm: "h-7 gap-1.5 rounded-md px-2.5 text-sm",
  md: "h-8 gap-2 rounded-md px-3.5 text-sm",
  lg: "h-10 gap-2 rounded-lg px-5 text-base",
  icon: "size-8 rounded-md",
  "icon-sm": "size-7 rounded-md",
};

/**
 * Buttons press in slightly (transform only) and change colour on hover.
 * Loading keeps the width steady and disables the button.
 */
export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", icon, iconEnd, loading, className, children, disabled, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center whitespace-nowrap font-medium",
        "transition-[background-color,color,box-shadow,transform,opacity] duration-150 ease-out active:scale-[0.97]",
        "disabled:pointer-events-none disabled:opacity-45 [&_svg]:size-4 [&_svg]:shrink-0",
        VARIANTS[variant],
        SIZES[size],
        className,
      )}
      {...rest}
    >
      {loading ? <Spinner className="size-4" /> : icon}
      {children}
      {iconEnd}
    </button>
  );
});
