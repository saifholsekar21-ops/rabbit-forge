"use client";

import { FormEvent, useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { createClient } from "@/lib/supabase/client";

export default function LoginPage() {
  const router = useRouter();
  const [mode, setMode] = useState<"login" | "signup">("login");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [workspace, setWorkspace] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setMessage("");

    try {
      const supabase = createClient();
      if (mode === "login") {
        const { error } = await supabase.auth.signInWithPassword({ email, password });
        if (error) throw error;
        router.replace("/");
        router.refresh();
      } else {
        const { data, error } = await supabase.auth.signUp({
          email,
          password,
          options: { emailRedirectTo: `${window.location.origin}/auth/callback?workspace=${encodeURIComponent(workspace.trim())}` },
        });
        if (error) throw error;

        if (data.session && data.user) {
          const slug = workspace.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
          if (slug.length < 2) throw new Error("Workspace name must produce a slug with at least two characters.");
          const { data: created, error: workspaceError } = await supabase
            .from("workspaces")
            .insert({ name: workspace.trim(), slug, owner_id: data.user.id })
            .select("id")
            .single();
          if (workspaceError) throw workspaceError;
          const { error: memberError } = await supabase
            .from("workspace_members")
            .insert({ workspace_id: created.id, user_id: data.user.id, role: "owner" });
          if (memberError) throw memberError;
          router.replace("/");
          router.refresh();
        } else {
          setMessage("Check your email to confirm your account, then sign in. Create your first workspace after confirmation.");
        }
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "Authentication failed. Please try again.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="auth-shell">
      <section className="auth-card">
        <Link className="auth-brand" href="/"><span className="brand-mark">↗</span> rabbit<span>forge</span></Link>
        <p className="auth-kicker">WEBHOOK DELIVERY INFRASTRUCTURE</p>
        <h1>{mode === "login" ? "Welcome back." : "Create your workspace."}</h1>
        <p className="auth-description">{mode === "login" ? "Sign in to inspect events and delivery health." : "Start with a secure account and an isolated workspace."}</p>
        <form onSubmit={submit} className="auth-form">
          {mode === "signup" && <label>Workspace name<input value={workspace} onChange={(e) => setWorkspace(e.target.value)} minLength={2} maxLength={80} required placeholder="Acme Engineering" /></label>}
          <label>Email address<input type="email" autoComplete="email" value={email} onChange={(e) => setEmail(e.target.value)} required placeholder="you@company.com" /></label>
          <label>Password<input type="password" autoComplete={mode === "login" ? "current-password" : "new-password"} minLength={8} value={password} onChange={(e) => setPassword(e.target.value)} required placeholder="At least 8 characters" /></label>
          <button className="auth-submit" disabled={busy}>{busy ? "Please wait…" : mode === "login" ? "Sign in" : "Create account"}</button>
        </form>
        {message && <p className="auth-message" role="status">{message}</p>}
        <p className="auth-switch">{mode === "login" ? "New to Rabbit Forge?" : "Already have an account?"} <button onClick={() => { setMode(mode === "login" ? "signup" : "login"); setMessage(""); }}>{mode === "login" ? "Create an account" : "Sign in"}</button></p>
        <p className="auth-footnote">Your workspace data is protected by database-level row security.</p>
      </section>
    </main>
  );
}
