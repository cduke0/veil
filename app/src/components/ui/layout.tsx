import { useId, type ReactNode } from "react";
import { motion } from "motion/react";
import { cn } from "@/lib/cn";
import { itemVariants } from "@/lib/motion";

export function Card({ children, className, as = "div" }: { children: ReactNode; className?: string; as?: "div" | "section" }) {
  const Tag = as;
  return <Tag className={cn("rounded-xl border border-line bg-surface shadow-card", className)}>{children}</Tag>;
}

/** Page title block. `aside` sits on the right (save state, actions). */
export function PageHeader({ title, description, aside }: { title: string; description?: ReactNode; aside?: ReactNode }) {
  return (
    <header className="mb-6 flex items-end justify-between gap-6">
      <div className="min-w-0">
        {/* Focusable from script only: focus lands here after moving to a page. */}
        <h1 tabIndex={-1} className="font-display text-2xl font-semibold tracking-[-0.01em] text-fg focus:outline-none">
          {title}
        </h1>
        {description && <p className="mt-1 max-w-[60ch] text-base text-fg-2">{description}</p>}
      </div>
      {aside && <div className="shrink-0">{aside}</div>}
    </header>
  );
}

/** A titled group of settings. Children are usually SettingRows inside a Card. */
export function Section({
  title,
  description,
  action,
  children,
  className,
}: {
  title?: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <motion.section variants={itemVariants} className={cn("mb-7 rounded-xl", className)} data-setting={typeof title === "string" ? title : undefined}>
      {(title || action) && (
        <div className="mb-2.5 flex items-end justify-between gap-4 px-1">
          <div>
            {title && <h2 className="text-sm font-semibold text-fg">{title}</h2>}
            {description && <p className="mt-0.5 text-sm text-fg-2">{description}</p>}
          </div>
          {action}
        </div>
      )}
      {children}
    </motion.section>
  );
}

/**
 * One setting: title + description on the left, a control on the right.
 * Pass `control` as a render function to get the ids for labelling.
 */
export function SettingRow({
  title,
  description,
  icon,
  control,
  children,
  className,
  disabled,
}: {
  title: ReactNode;
  description?: ReactNode;
  icon?: ReactNode;
  control?: ReactNode | ((ids: { labelId: string; descId: string; controlId: string }) => ReactNode);
  children?: ReactNode;
  className?: string;
  disabled?: boolean;
}) {
  const base = useId();
  const ids = { labelId: `${base}-l`, descId: `${base}-d`, controlId: `${base}-c` };
  return (
    <div
      data-setting={typeof title === "string" ? title : undefined}
      className={cn(
        "flex items-center gap-4 px-4 py-3.5 [&+&]:border-t [&+&]:border-line",
        disabled && "opacity-55",
        className,
      )}
    >
      {icon && (
        <div className="grid size-8 shrink-0 place-items-center rounded-lg bg-surface-2 text-fg-2 [&_svg]:size-4">{icon}</div>
      )}
      <div className="min-w-0 flex-1">
        <label id={ids.labelId} htmlFor={ids.controlId} className="block text-base font-medium text-fg">
          {title}
        </label>
        {description && (
          <div id={ids.descId} className="mt-0.5 text-sm text-fg-2">
            {description}
          </div>
        )}
        {children}
      </div>
      {control && <div className="shrink-0">{typeof control === "function" ? control(ids) : control}</div>}
    </div>
  );
}

/** Page body with staggered section entrance. */
export function PageBody({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <motion.div initial="hidden" animate="show" variants={{ hidden: {}, show: { transition: { staggerChildren: 0.04 } } }} className={className}>
      {children}
    </motion.div>
  );
}
