# ดูกล้องจากนอกร้านด้วย SafeView (ใช้ PC เก่าเป็นสะพาน)

ใช้ **Tailscale** (ฟรีสำหรับใช้เอง) ทำ "อุโมงค์ส่วนตัว" จาก Mac ของเราไปถึงเน็ตในร้าน
พอต่อแล้ว SafeView บน Mac จะเห็น NVR (192.168.1.100) เหมือนนั่งอยู่ในร้าน · **ไม่ต้องเปิดพอร์ตเราเตอร์ · ไม่ต้องแก้แอป**

## 1. PC เก่าที่ร้าน (ทำครั้งเดียว)
1. ต่อสาย LAN เข้าเน็ตวงเดียวกับตู้ NVR · Windows 10/11 64-bit
2. ปิด Sleep: Settings › System › Power › Screen and sleep → **Never**
3. โหลด Tailscale: https://tailscale.com/download/windows → ติดตั้ง → **Log in ด้วยบัญชี Google เดียวกับที่จะใช้บน Mac**
4. คลิกขวาปุ่ม Start → **Terminal (Admin)** หรือ PowerShell (Admin) แล้วพิมพ์
   ```
   tailscale set --advertise-routes=192.168.1.0/24
   ```
   (ถ้า IP NVR ไม่ใช่ 192.168.1.x ให้เปลี่ยนเลข 3 ชุดแรกตาม)
5. เปิดหน้า https://login.tailscale.com/admin/machines → เครื่อง PC ร้านจะมีป้าย **Subnets** → กด ⋯ › **Edit route settings** → ติ๊ก 192.168.1.0/24 → **Save**
6. (แนะนำ) ที่เครื่องเดียวกัน กด ⋯ › **Disable key expiry** เครื่องจะได้ไม่หลุดเองทุก 6 เดือน

## 2. Mac ของ Jay
1. โหลด Tailscale: https://tailscale.com/download/mac → Log in บัญชีเดียวกัน
2. เปิด SafeView → Live View → กล้องแคชเชียร์ ภาพควรขึ้น

## ถ้ายังไม่ขึ้น
- เปิด Safari พิมพ์ `http://192.168.1.100` ถ้าไม่ขึ้นหน้า Hikvision = อุโมงค์ยังไม่ทำงาน (เช็กข้อ 5 ว่ากด Save แล้ว และ PC ร้านยังเปิดอยู่)
- เน็ตที่ Mac ใช้อยู่ ต้องไม่ใช่ 192.168.1.x เหมือนร้าน (ถ้าเหมือน ให้ถามผม)
