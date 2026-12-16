import { type ReactNode } from "react";
import { Navigate } from "react-router-dom";
import { useAuth } from "../context/AuthContext";

interface RequireRoleProps {
  /** Allowed user roles. Omit to require any authenticated user. */
  roles?: string[];
  /** Fallback route when the user's role is not allowed (default: "/"). */
  fallback?: string;
  /** Optional redirect specifically when an admin visits a reseller-only view. */
  redirectAdminTo?: string;
  children: ReactNode;
}

/**
 * Route-level authorization wrapper that redirects BEFORE mounting the target page
 * component, preventing React Rules-of-Hooks violations caused by early
 * `if (user.role !== "admin") return <Navigate />` guards inside page components.
 */
export default function RequireRole({
  roles,
  fallback = "/",
  redirectAdminTo,
  children,
}: RequireRoleProps) {
  const { user, loading } = useAuth();

  if (loading) {
    return (
      <div className="flex items-center justify-center min-h-[50vh]">
        <div className="w-6 h-6 border-2 border-dark-600 border-t-rust-500 rounded-full animate-spin" />
      </div>
    );
  }

  if (!user || !user.email) {
    return <Navigate to="/login" replace />;
  }

  if (redirectAdminTo && user.role === "admin") {
    return <Navigate to={redirectAdminTo} replace />;
  }

  if (roles && roles.length > 0 && !roles.includes(user.role)) {
    return <Navigate to={fallback} replace />;
  }

  return <>{children}</>;
}
