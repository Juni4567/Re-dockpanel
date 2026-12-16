import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import ConfirmDialog from "../components/ConfirmDialog";
import PageErrorBoundary from "../components/PageErrorBoundary";

const mockUseAuth = vi.fn();

vi.mock("../context/AuthContext", () => ({
  useAuth: () => mockUseAuth(),
}));

import RequireRole from "../components/RequireRole";

describe("Milestone 2: RequireRole route guard", () => {
  beforeEach(() => {
    mockUseAuth.mockReset();
  });

  it("renders a loading state while auth is resolving", () => {
    mockUseAuth.mockReturnValue({ user: null, loading: true });
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/users"]}>
        <RequireRole roles={["admin"]}>
          <div>Secret Admin Page</div>
        </RequireRole>
      </MemoryRouter>
    );
    expect(html).not.toContain("Secret Admin Page");
    expect(html).toContain("animate-spin");
  });

  it("redirects unauthenticated users (or empty email) away from protected content", () => {
    mockUseAuth.mockReturnValue({ user: { id: "1", email: "", role: "admin" }, loading: false });
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/users"]}>
        <Routes>
          <Route
            path="/users"
            element={
              <RequireRole roles={["admin"]}>
                <div>Secret Admin Page</div>
              </RequireRole>
            }
          />
          <Route path="/login" element={<div>Login Screen</div>} />
        </Routes>
      </MemoryRouter>
    );
    expect(html).not.toContain("Secret Admin Page");
  });

  it("blocks non-admin roles before mounting admin page components", () => {
    mockUseAuth.mockReturnValue({
      user: { id: "2", email: "user@example.com", role: "user" },
      loading: false,
    });
    const childSpy = vi.fn(() => <div>Secret Admin Page</div>);
    const Guarded = () => childSpy();
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/users"]}>
        <RequireRole roles={["admin"]}>
          <Guarded />
        </RequireRole>
      </MemoryRouter>
    );
    expect(childSpy).not.toHaveBeenCalled();
    expect(html).not.toContain("Secret Admin Page");
  });

  it("redirects admins when redirectAdminTo is configured and blocks regular users when roles=['reseller']", () => {
    mockUseAuth.mockReturnValue({
      user: { id: "1", email: "admin@example.com", role: "admin" },
      loading: false,
    });
    const childSpy = vi.fn(() => <div>Reseller Only</div>);
    const ResellerView = () => childSpy();
    const adminHtml = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/reseller"]}>
        <RequireRole roles={["reseller"]} redirectAdminTo="/resellers">
          <ResellerView />
        </RequireRole>
      </MemoryRouter>
    );
    expect(childSpy).not.toHaveBeenCalled();
    expect(adminHtml).not.toContain("Reseller Only");

    mockUseAuth.mockReturnValue({
      user: { id: "2", email: "user@example.com", role: "user" },
      loading: false,
    });
    const userHtml = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/reseller"]}>
        <RequireRole roles={["reseller"]} redirectAdminTo="/resellers">
          <ResellerView />
        </RequireRole>
      </MemoryRouter>
    );
    expect(childSpy).not.toHaveBeenCalled();
    expect(userHtml).not.toContain("Reseller Only");

    mockUseAuth.mockReturnValue({
      user: { id: "3", email: "reseller@example.com", role: "reseller" },
      loading: false,
    });
    const resellerHtml = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/reseller"]}>
        <RequireRole roles={["reseller"]} redirectAdminTo="/resellers">
          <ResellerView />
        </RequireRole>
      </MemoryRouter>
    );
    expect(childSpy).toHaveBeenCalledTimes(1);
    expect(resellerHtml).toContain("Reseller Only");
  });

  it("renders children when user role is authorized", () => {
    mockUseAuth.mockReturnValue({
      user: { id: "1", email: "admin@example.com", role: "admin" },
      loading: false,
    });
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/users"]}>
        <RequireRole roles={["admin"]}>
          <div>Secret Admin Page</div>
        </RequireRole>
      </MemoryRouter>
    );
    expect(html).toContain("Secret Admin Page");
  });
});

describe("Milestone 2: PageErrorBoundary", () => {
  it("renders children when no error is present", () => {
    const html = renderToStaticMarkup(
      <PageErrorBoundary resetKey="/sites:local">
        <div>Healthy Route</div>
      </PageErrorBoundary>
    );
    expect(html).toContain("Healthy Route");
  });

  it("derives error state with message and fallback default", () => {
    expect(PageErrorBoundary.getDerivedStateFromError(new Error("Boom"))).toEqual({
      hasError: true,
      errorMessage: "Boom",
    });
    expect(PageErrorBoundary.getDerivedStateFromError(new Error(""))).toEqual({
      hasError: true,
      errorMessage: "An unexpected rendering error occurred.",
    });
  });

  it("renders accessible alert recovery UI and clears error when resetKey changes", () => {
    const boundary = new PageErrorBoundary({
      resetKey: "/sites:local",
      children: <div>Page</div>,
    });
    boundary.state = { hasError: true, errorMessage: "Cannot read properties of undefined" };

    const rendered = renderToStaticMarkup(boundary.render() as React.ReactElement);
    expect(rendered).toContain('role="alert"');
    expect(rendered).toContain("This page ran into an error");
    expect(rendered).toContain("Cannot read properties of undefined");
    expect(rendered).toContain("Try Again");
    expect(rendered).toContain("Back to Dashboard");

    const nextBoundary = new PageErrorBoundary({
      resetKey: "/databases:local",
      children: <div>Page</div>,
    });
    nextBoundary.state = { hasError: true, errorMessage: "Cannot read properties of undefined" };
    const setStateSpy = vi.spyOn(nextBoundary, "setState").mockImplementation(() => {});
    nextBoundary.componentDidUpdate({ resetKey: "/sites:local", children: <div>Page</div> });
    expect(setStateSpy).toHaveBeenCalledWith({ hasError: false, errorMessage: "" });
  });
});

describe("Milestone 2: ConfirmDialog theme contrast & semantics", () => {
  it("uses theme-aware text-dark-50 for modal heading instead of hardcoded text-white", () => {
    const html = renderToStaticMarkup(
      <ConfirmDialog
        title="Discard Unsaved Changes?"
        label="Unsaved edits will be lost."
        confirmLabel="Discard"
        tone="warn"
        consequences={["Changes in index.php will not be written to disk."]}
        onConfirm={vi.fn()}
        onCancel={vi.fn()}
      />
    );
    expect(html).toContain('role="alertdialog"');
    expect(html).toContain('aria-modal="true"');
    expect(html).toContain("Discard Unsaved Changes?");
    expect(html).toMatch(/<h3[^>]*text-dark-50[^>]*>Discard Unsaved Changes\?<\/h3>/);
    expect(html).not.toMatch(/<h3[^>]*text-white/);
  });
});
