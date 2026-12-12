import { Component, type ErrorInfo, type ReactNode } from "react";

type State = { error: Error | null };

export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("UI rendering error:", error, info.componentStack);
  }

  render() {
    if (this.state.error) {
      return (
        <main className="error-boundary" role="alert" style={{ padding: "32px", maxWidth: "560px", margin: "40px auto" }}>
          <h2>界面渲染遇到异常</h2>
          <p>{this.state.error.message || "发生了未知的界面状态错误。"}</p>
          <button type="button" className="primary" onClick={() => this.setState({ error: null })}>
            尝试恢复界面
          </button>
        </main>
      );
    }
    return this.props.children;
  }
}

