import { useId } from "react";
import { t, type ThemeSettings } from "@obop/ui";

function ThemeSlider<T extends string>({
  label,
  name,
  value,
  options,
  onChange,
}: {
  label: string;
  name: string;
  value: T;
  options: Record<T, string>;
  onChange: (value: T) => void;
}) {
  const ticks = useId();
  const steps = Object.keys(options) as T[];
  const index = steps.indexOf(value);
  return (
    <div className="theme-slider">
      <div>
        <span className="overline">{label}</span>
        <strong>{options[value]}</strong>
      </div>
      <input
        type="range"
        min={0}
        max={steps.length - 1}
        step={1}
        list={ticks}
        aria-label={name}
        aria-valuetext={options[value]}
        value={index}
        onChange={(event) => onChange(steps[event.currentTarget.valueAsNumber]!)}
      />
      <datalist id={ticks}>
        {steps.map((step, i) => (
          <option key={step} value={i} />
        ))}
      </datalist>
      <div aria-hidden="true">
        <span>{options[steps[0]!]}</span>
        <span>{options[steps[steps.length - 1]!]}</span>
      </div>
    </div>
  );
}

export function ThemeSliders({
  theme,
  onChange,
  preview = false,
}: {
  theme: ThemeSettings;
  onChange: (patch: Partial<ThemeSettings>) => void;
  preview?: boolean;
}) {
  return (
    <>
      <ThemeSlider
        label={t("Density")}
        name={preview ? t("Brand book density") : t("Density")}
        value={theme.density}
        options={{
          compact: t("Compact"),
          snug: t("Snug"),
          comfortable: t("Comfortable"),
          relaxed: t("Relaxed"),
          sparse: t("Sparse"),
        }}
        onChange={(density) => onChange({ density })}
      />
      <ThemeSlider
        label={t("Corners")}
        name={preview ? t("Brand book corners") : t("Corners")}
        value={theme.radius}
        options={{
          sharp: t("Sharp"),
          slight: t("Slightly rounded"),
          soft: t("Soft"),
          rounded: t("Rounded"),
          round: t("Round"),
        }}
        onChange={(radius) => onChange({ radius })}
      />
    </>
  );
}
