import { Component, type ReactNode } from "react";

/** Shows `fallback` where `children` threw while drawing, so the rest of the page keeps drawing; a new `rev` tries them again. */
export class Boundary extends Component<{ name: string; rev: unknown; fallback: ReactNode; children: ReactNode }, { failed: boolean; rev: unknown }> {
  state = { failed: false, rev: this.props.rev };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: { rev: unknown }, state: { rev: unknown }) {
    return props.rev === state.rev ? null : { failed: false, rev: props.rev };
  }

  componentDidCatch(error: unknown) {
    console.error(`${this.props.name} failed to draw`, error);
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}
