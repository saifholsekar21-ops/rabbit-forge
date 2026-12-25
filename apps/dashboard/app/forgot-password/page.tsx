"use client";

import { FormEvent, useState } from "react";
import Link from "next/link";
import { createClient } from "@/lib/supabase/client";

export default function ForgotPasswordPage() {
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState("");

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError("");

    try {
      const redirectTo = new URL(
        "/auth/callback?next=%2Freset-password",
        window.location.origin,
      ).toString();
      const { error: requestError } = await createClient().auth.resetPasswordForEmail(
        email.trim(),
        { redirectTo },
      );

      if (requestError) {
        // Keep account existence private, but do not report a failed request as sent.
        setError("We couldn't send a reset link right now. Check the address and try again shortly.");
        return;
      }

      setSent(true);
    } catch {
      setError("We couldn't send a reset link right now. Check your connection and try again shortly.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="auth-shell">
      <section className="auth-card">
        <Link className="auth-brand" href="/">↗ rabbit<span>forge</span></Link>
        <p className="auth-kicker">ACCOUNT RECOVERY</p>
        <h1>Reset your password.</h1>
        <p className="auth-description">Enter the email address associated with your account.</p>
        {sent ? (
          <p className="auth-message" role="status">
            If an account exists for that address, a reset link will be sent shortly.
          </p>
        ) : (
          <form onSubmit={submit} className="auth-form">
            <label>
              Email address
              <input
                type="email"
                autoComplete="email"
                required
                value={email}
                onChange={(event) => setEmail(event.target.value)}
              />
            </label>
            <button className="auth-submit" disabled={busy}>
              {busy ? "Sending…" : "Send reset link"}
            </button>
            {error && <p className="auth-message" role="alert">{error}</p>}
          </form>
        )}
        <p className="auth-switch"><Link href="/login">Back to sign in</Link></p>
      </section>
    </main>
  );
}
