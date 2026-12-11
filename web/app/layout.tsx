import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "Zahl Studio — Recursive Agent Society",
  description:
    "Personalized recursive agent society studio connected securely over Tailscale VPN to zahl-be.",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
