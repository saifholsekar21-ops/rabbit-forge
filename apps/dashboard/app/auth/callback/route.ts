import { NextResponse, type NextRequest } from "next/server";
import { createClient } from "@/lib/supabase/server";

export async function GET(request: NextRequest) {
  const code = request.nextUrl.searchParams.get("code");
  if (code) {
    const supabase = await createClient();
    const { error } = await supabase.auth.exchangeCodeForSession(code);
    if (!error) {
      const workspaceName = request.nextUrl.searchParams.get("workspace")?.trim();
      if (workspaceName) {
        const slug = workspaceName.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
        if (slug.length >= 2 && slug.length <= 80) {
          const { data: userData } = await supabase.auth.getUser();
          const userId = userData.user?.id;
          if (userId) {
            const { data: workspace } = await supabase
              .from("workspaces")
              .insert({ name: workspaceName.slice(0, 80), slug, owner_id: userId })
              .select("id")
              .single();
            if (workspace) {
              await supabase.from("workspace_members").insert({
                workspace_id: workspace.id,
                user_id: userId,
                role: "owner",
              });
            }
          }
        }
      }
      return NextResponse.redirect(new URL("/", request.url));
    }
  }

  return NextResponse.redirect(new URL("/login?error=confirmation", request.url));
}
