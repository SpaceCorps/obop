// Stories for `CopyButton` in Component Story Format 3, written with no dependency on Storybook; the
// web Storybook picks them up through its story glob over `web/packages/*/src`. `vitest` does not
// collect them; `copy-button.test.tsx` covers the behaviour.
import "./styles.css";
import { CopyButton } from "./extras.tsx";

export default { title: "Actions/Copy button" };

type Story = { render: () => React.ReactNode };

const ADDRESS = "https://erp.example.test/#/crm/lead?id=42";

/** Under the thing it copies: an answer, a message. */
export const Plain: Story = { render: () => <CopyButton text={ADDRESS} /> };

/** With words of its own, where "Copy" would not say what. */
export const Named: Story = {
  render: () => <CopyButton text={ADDRESS} label="Copy the address" />,
};
