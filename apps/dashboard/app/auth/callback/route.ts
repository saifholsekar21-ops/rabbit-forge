import { NextResponse, type NextRequest } from "next/server";
import { createClient } from "@/lib/supabase/server";
const allowed = new Set(["/", "/reset-password"]);
export async function GET(request:NextRequest) {
 const requested=request.nextUrl.searchParams.get("next")??"/";
 const destination=allowed.has(requested)?requested:"/";
 const code=request.nextUrl.searchParams.get("code");
 if(!code)return NextResponse.redirect(new URL(destination==="/reset-password"?"/login?error=recovery":"/login?error=confirmation",request.url));
 const supabase=await createClient();const {error}=await supabase.auth.exchangeCodeForSession(code);
 if(error)return NextResponse.redirect(new URL(destination==="/reset-password"?"/login?error=recovery":"/login?error=confirmation",request.url));
 const name=request.nextUrl.searchParams.get("workspace")?.trim();
 if(name){const slug=name.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g,"-").replace(/^-|-$/g,"");if(name.length<2||name.length>80||slug.length<2||slug.length>80)return NextResponse.redirect(new URL("/login?error=confirmation",request.url));
 const {error:workspaceError}=await supabase.rpc("create_workspace_for_current_user",{p_name:name,p_slug:slug});if(workspaceError&&workspaceError.code!=="23505")return NextResponse.redirect(new URL("/login?error=confirmation",request.url));}
 return NextResponse.redirect(new URL(destination,request.url));
}