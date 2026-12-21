// Stories for the label inside the control (`Select`, `Input`, `PrefixBox`) in Component Story
// Format 3, written with no dependency on Storybook; the web Storybook picks them up through its
// story glob over `web/packages/*/src`. `vitest` does not collect them; `prefix.test.tsx` covers
// the behaviour.
import "./styles.css";
import { Input, Select } from "./primitives.tsx";

export default { title: "Forms/Label inside the control" };

type Story = { render: () => React.ReactNode };

const options = (
  <>
    <option>English</option>
    <option>Deutsch</option>
    <option>Svenska</option>
  </>
);

const frame = (width: string, children: React.ReactNode, dir?: "rtl") => (
  <div dir={dir} style={{ width, maxWidth: "100%", display: "grid", gap: "var(--space-3, 12px)" }}>
    {children}
  </div>
);

export const SelectField: Story = {
  render: () => frame("24rem", <Select label="Language">{options}</Select>),
};

export const DateInput: Story = {
  render: () => frame("24rem", <Input label="Due date" type="date" />),
};

export const NumberInput: Story = {
  render: () => frame("24rem", <Input label="Quantity" type="number" defaultValue={3} />),
};

export const LongLabelTruncates: Story = {
  render: () =>
    frame(
      "16rem",
      <Select label="The language in which every document and notification is sent">
        {options}
      </Select>,
    ),
};

export const Required: Story = {
  render: () =>
    frame(
      "24rem",
      <Select label="Language" required>
        {options}
      </Select>,
    ),
};

export const WithError: Story = {
  render: () =>
    frame(
      "24rem",
      <Select label="Language" error="Choose a language.">
        {options}
      </Select>,
    ),
};

export const Disabled: Story = {
  render: () =>
    frame(
      "24rem",
      <Select label="Language" disabled>
        {options}
      </Select>,
    ),
};

export const RightToLeft: Story = {
  render: () => frame("24rem", <Select label="اللغة">{options}</Select>, "rtl"),
};

export const Narrow20rem: Story = {
  render: () =>
    frame(
      "20rem",
      <>
        <Select label="Language">{options}</Select>
        <Input label="Due date" type="date" />
        <Input label="Quantity" type="number" />
      </>,
    ),
};
