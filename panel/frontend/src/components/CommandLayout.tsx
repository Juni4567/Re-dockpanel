import { Link } from "react-router-dom";
import { useLayoutState, badgeCount, isLightTheme } from "../hooks/useLayoutState";
import { useBranding } from "../context/BrandingContext";
import { Icon } from "../data/icons";
import { isDesktopApp, getCommandShortcutLabel } from "../utils/desktop";
import LayoutSwitcher from "./LayoutSwitcher";
import Sidebar from "./Sidebar";

export function CommandSidebarChrome({
  showHeader,
  flatNav,
}: {
  showHeader: boolean;
  flatNav: boolean;
}) {
  const state = useLayoutState();

  return (
    <>
      {state.sidebarOpen && (
        <div
          className="fixed inset-0 bg-black/50 z-40 md:hidden"
          role="presentation"
          onClick={() => state.setSidebarOpen(false)}
        />
      )}
      <Sidebar showHeader={showHeader} flatNav={flatNav} />
    </>
  );
}

function NotificationBellLink({
  notifCount,
  linkClass,
  iconClass,
  badgeClass,
}: {
  notifCount: number;
  linkClass: string;
  iconClass: string;
  badgeClass: string;
}) {
  return (
    <Link
      to="/notifications"
      className={linkClass}
      title={
        notifCount > 0
          ? `${notifCount} unread notification${notifCount === 1 ? "" : "s"}`
          : "Notifications"
      }
      aria-label="Notifications"
    >
      <svg
        className={iconClass}
        fill="none"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth={1.5}
        aria-hidden="true"
      >
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M14.857 17.082a23.848 23.848 0 005.454-1.31A8.967 8.967 0 0118 9.75v-.7V9A6 6 0 006 9v.75a8.967 8.967 0 01-2.312 6.022c1.733.64 3.56 1.085 5.455 1.31m5.714 0a24.255 24.255 0 01-5.714 0m5.714 0a3 3 0 11-5.714 0"
        />
      </svg>
      {notifCount > 0 && (
        <span className={badgeClass}>
          {badgeCount(notifCount)}
        </span>
      )}
    </Link>
  );
}

export function CommandHeaderChrome({ showHeader }: { showHeader: boolean }) {
  const state = useLayoutState();
  const branding = useBranding();
  const isLight = isLightTheme(state.theme);
  const isDesktop = isDesktopApp();

  if (showHeader) {
    return (
      <header className="h-16 border-b flex items-center justify-between px-6 shrink-0 bg-dark-900 border-dark-700">
        {/* Mobile hamburger */}
        <button
          type="button"
          className="p-2 md:hidden rounded-lg text-dark-400 hover:text-dark-50"
          onClick={() => state.setSidebarOpen(true)}
          aria-label="Open menu"
          aria-expanded={state.sidebarOpen}
        >
          <svg
            className="w-5 h-5"
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth={2}
          >
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              d="M3.75 6.75h16.5M3.75 12h16.5m-16.5 5.25h16.5"
            />
          </svg>
        </button>

        {/* Search */}
        <div className="flex-1 flex items-center max-w-md">
          <button
            type="button"
            onClick={() =>
              window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true }))
            }
            className="w-full flex items-center gap-2 pl-3 pr-4 py-2 border rounded-lg text-sm transition-all bg-dark-950 border-dark-700 text-dark-400 hover:border-rust-500/50"
          >
            <svg
              className="w-4 h-4"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth={2}
            >
              <circle cx="11" cy="11" r="8" />
              <line x1="21" y1="21" x2="16.65" y2="16.65" />
            </svg>
            <span className="flex-1 text-left">Search...</span>
            <kbd className="text-[10px] px-1.5 py-0.5 border rounded border-dark-700 bg-dark-800 text-dark-400">
              {getCommandShortcutLabel()}
            </kbd>
          </button>
        </div>

        {/* Right side */}
        <div className="flex items-center gap-3">
          <NotificationBellLink
            notifCount={state.notifCount}
            linkClass="relative p-2 rounded-lg transition-colors text-dark-400 hover:text-dark-50 hover:bg-dark-800"
            iconClass="w-4 h-4"
            badgeClass="absolute top-0.5 right-0.5 w-4 h-4 bg-danger-500 text-white text-[10px] font-bold rounded-full flex items-center justify-center"
          />
          {!isDesktop && state.firingCount > 0 && (
            <Link
              to="/monitoring?tab=alerts"
              title={`${state.firingCount} firing alert${state.firingCount === 1 ? "" : "s"}`}
              className="flex items-center gap-1.5 px-2.5 py-1.5 text-xs font-bold bg-danger-500/15 text-danger-400 rounded-lg hover:bg-danger-500/25 transition-colors"
            >
              <svg
                className="w-4 h-4"
                fill="none"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth={1.5}
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d="M12 9v3.75m-9.303 3.376c-.866 1.5.217 3.374 1.948 3.374h14.71c1.73 0 2.813-1.874 1.948-3.374L13.949 3.378c-.866-1.5-3.032-1.5-3.898 0L2.697 16.126zM12 15.75h.007v.008H12v-.008z"
                />
              </svg>
              {badgeCount(state.firingCount)} firing
            </Link>
          )}
          <div className="h-6 w-px hidden sm:block bg-dark-700" />
          <button
            type="button"
            onClick={state.cycleTheme}
            className="p-2 rounded-lg transition-colors text-dark-400 hover:text-dark-50 hover:bg-dark-800"
            title={`Theme: ${state.theme}`}
            aria-label="Cycle theme"
          >
            <svg
              className="w-4 h-4"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth={1.5}
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                d="M4.098 19.902a3.75 3.75 0 0 0 5.304 0l6.401-6.402M6.75 21A3.75 3.75 0 0 1 3 17.25V4.125C3 3.504 3.504 3 4.125 3h5.25c.621 0 1.125.504 1.125 1.125v4.072M6.75 21a3.75 3.75 0 0 0 3.75-3.75V8.197M6.75 21h13.125c.621 0 1.125-.504 1.125-1.125v-5.25c0-.621-.504-1.125-1.125-1.125h-4.072M10.5 8.197l2.88-2.88c.438-.439 1.15-.439 1.59 0l3.712 3.713c.44.44.44 1.152 0 1.59l-2.88 2.88M6.75 17.25h.008v.008H6.75v-.008Z"
              />
            </svg>
          </button>
          <div className="hidden sm:block">
            <LayoutSwitcher variant={isLight ? "light" : "dark"} />
          </div>
          <div className="hidden sm:flex items-center gap-2">
            <div className="w-8 h-8 rounded-full flex items-center justify-center font-semibold text-sm bg-rust-500/15 text-rust-400">
              {state.user.email[0]?.toUpperCase()}
            </div>
            <div className="text-left">
              <p className="text-sm font-medium leading-none text-dark-100">
                {state.user.email.split("@")[0]}
              </p>
              <p className="text-xs mt-0.5 text-dark-400">{state.user.role}</p>
            </div>
          </div>
          <button
            type="button"
            onClick={state.logout}
            className="p-1.5 text-dark-400 hover:text-dark-100 rounded-lg"
            title="Logout"
            aria-label="Logout"
          >
            <Icon name="logout" className="w-4 h-4" />
          </button>
        </div>
      </header>
    );
  }

  return (
    <div className="sticky top-0 z-30 flex items-center gap-3 px-4 py-3 bg-dark-900/80 backdrop-blur-lg border-b border-dark-600 md:hidden">
      <button
        type="button"
        onClick={() => state.setSidebarOpen(true)}
        className="p-2 text-dark-200 hover:text-dark-50 hover:bg-dark-700 rounded-lg"
        aria-label="Open sidebar"
        aria-expanded={state.sidebarOpen}
      >
        <svg
          className="w-6 h-6"
          fill="none"
          viewBox="0 0 24 24"
          stroke="currentColor"
          strokeWidth={2}
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            d="M3.75 6.75h16.5M3.75 12h16.5m-16.5 5.25h16.5"
          />
        </svg>
      </button>
      <span className="text-base font-bold logo-glow">
        {branding.hideBranding ? (
          ""
        ) : branding.panelName === "DockPanel" ? (
          <>
            <span className="text-rust-400">Re-Dock</span>
            <span className="text-dark-50">Panel</span>
          </>
        ) : (
          <span className="text-dark-50">{branding.panelName}</span>
        )}
      </span>
      <div className="ml-auto flex items-center gap-1">
        <button
          type="button"
          onClick={() =>
            window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true }))
          }
          className="p-2 rounded-lg text-dark-200 hover:text-dark-50 hover:bg-dark-700 transition-colors"
          title={`Search (${getCommandShortcutLabel()})`}
          aria-label="Search"
        >
          <Icon name="search" className="w-5 h-5" />
        </button>
        <NotificationBellLink
          notifCount={state.notifCount}
          linkClass="relative p-2 rounded-lg text-dark-200 hover:text-dark-50 hover:bg-dark-700 transition-colors"
          iconClass="w-5 h-5"
          badgeClass="absolute top-0.5 right-0.5 w-4 h-4 bg-danger-500 text-white text-[10px] font-bold rounded-full flex items-center justify-center"
        />
      </div>
    </div>
  );
}

export default CommandSidebarChrome;
