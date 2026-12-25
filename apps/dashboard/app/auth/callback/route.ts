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
 return NextResponse.redirect(new URL(destination,request.url));
}