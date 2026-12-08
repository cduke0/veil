import type { ReactNode } from "react";
import { SettingRow } from "./layout";
import { Switch } from "./switch";

/** A setting row whose control is a switch, labelled by the row title. */
export function SwitchRow({
  title,
  description,
  icon,
  checked,
  onChange,
  disabled,
  children,
}: {
  title: ReactNode;
  description?: ReactNode;
  icon?: ReactNode;
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  children?: ReactNode;
}) {
  return (
    <SettingRow
      title={title}
      description={description}
      icon={icon}
      disabled={disabled}
      control={({ controlId, descId }) => (
        <Switch
          id={controlId}
          checked={checked}
          onChange={onChange}
          disabled={disabled}
          aria-describedby={description ? descId : undefined}
        />
      )}
    >
      {children}
    </SettingRow>
  );
}
