import { Component, type ErrorInfo, type ReactNode } from "react";
import { logger } from "../utils/logger";

interface Props {
  children: ReactNode;
  /** Change this key (e.g. pathname + activeServerId) to automatically recover on navigation. */
  resetKey?: string;
}

interface State {
  hasError: boolean;
  errorMessage: string;
}

/**
 * Per-route error boundary rendered inside LayoutShell so a runtime crash in one
 * page keeps the navigation shell intact and lets the user retry or navigate away
 * without a full-page reload (distinct from ChunkErrorBoundary in main.tsx).
 */
export default class PageErrorBoundary extends Component<Props, State> {
  constructor(props: Props) {
    super(props);
    this.state = { hasError: false, errorMessage: "" };
  }

  static getDerivedStateFromError(error: Error): State {
    return {
      hasError: true,
      errorMessage: error?.message || "An unexpected rendering error occurred.",
    };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    logger.error("Page render error:", error, info.componentStack);
  }

  componentDidUpdate(prevProps: Props) {
    if (this.state.hasError && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ hasError: false, errorMessage: "" });
    }
  }

  handleRetry = () => {
    this.setState({ hasError: false, errorMessage: "" });
  };

  render() {
    if (this.state.hasError) {
      return (
        <div
          role="alert"
          className="flex flex-col items-center justify-center min-h-[60vh] p-6 text-center"
        >
          <div className="max-w-md w-full rounded-xl border border-danger-500/30 bg-dark-950 p-6 shadow-xl">
            <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-full bg-danger-500/15 text-danger-400">
              <svg
                className="w-6 h-6"
                fill="none"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth={1.75}
                aria-hidden="true"
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d="M12 9v3.75m9-.75a9 9 0 11-18 0 9 9 0 0118 0zm-9 3.75h.008v.008H12v-.008z"
                />
              </svg>
            </div>
            <h2 className="text-base font-semibold text-dark-50 mb-1">
              This page ran into an error
            </h2>
            <p className="text-xs text-dark-300 font-mono break-words mb-5">
              {this.state.errorMessage}
            </p>
            <div className="flex items-center justify-center gap-3">
              <button
                type="button"
                onClick={this.handleRetry}
                className="px-4 py-2 rounded-lg bg-rust-500 text-white text-sm font-medium hover:bg-rust-600 transition-colors"
              >
                Try Again
              </button>
              <a
                href="/"
                className="px-4 py-2 rounded-lg border border-dark-600 bg-dark-800 text-dark-200 text-sm font-medium hover:bg-dark-700 transition-colors"
              >
                Back to Dashboard
              </a>
            </div>
          </div>
        </div>
      );
    }

    return this.props.children;
  }
}
