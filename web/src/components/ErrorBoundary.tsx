import { Component, type ReactNode } from "react";

/** Scope a failure to the smallest usable part of a page. A changed route
 * key remounts this boundary without losing the player or the session. */
export class ErrorBoundary extends Component<
  { children: ReactNode; fallback: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}
