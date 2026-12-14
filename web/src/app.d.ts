declare global {
  namespace App {
    interface Locals {
      user?: { email: string; sub: string };
    }
  }
}
export {};
