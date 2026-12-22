package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.util.Base64

class WakeTest {
    @Test fun packetIsSixFFAndSixteenCopiesOfOneUnicastMac(){
        val mac=byteArrayOf(2,0x12,0x34,0x56,0x78,0x9a.toByte())
        val packet=Wake.packet("02-12-34-56-78-9a")
        assertEquals(9,Wake.PORT);assertEquals(102,packet.size);assertArrayEquals(ByteArray(6){0xff.toByte()},packet.sliceArray(0..5))
        repeat(16){i->assertArrayEquals(mac,packet.copyOfRange(6+i*6,12+i*6))}
    }
    @Test fun validateTheManualMacNeverAcceptsBroadcastOrMulticast(){
        for(s in listOf(null,"","00:00:00:00:00:00","FF:FF:FF:FF:FF:FF","01:00:5E:01:02:03","GG:22:33:44:55:66","01:02","02:00:00:ff-a0-10","00112233445566","02:01:02:03:04:05 payload"))
            assertNull(s,Wake.macOrNull(s))
        assertEquals("02:12:34:56:78:9A",Wake.macOrNull("02123456789a"))
    }
    @Test fun computesOnlyDirectedBroadcastForPairedLocalSubnet(){
        assertEquals("192.168.213.255",Wake.broadcast("192.168.213.21",24,"192.168.213.2"))
        assertEquals("192.168.213.127",Wake.broadcast("192.168.213.21",25,"192.168.213.2"))
        assertEquals("10.0.1.255",Wake.broadcast("10.0.1.20",23,"10.0.0.24"))
        assertNull(Wake.broadcast("192.168.12.2",24,"192.168.213.2"))
        assertNull(Wake.broadcast("192.168.213.2",24,"192.168.213.2"))
        assertNull(Wake.broadcast("192.168.213.21",24,"192.168.213.255"))
        assertNull(Wake.broadcast("192.168.213.0",24,"192.168.213.21"))
        assertNull(Wake.broadcast("8.8.8.8",24,"8.8.8.99"))
        assertNull(Wake.broadcast("192.168.213.2",12,"192.168.213.21"))
        assertNull(Wake.broadcast("10.0.0.1",31,"10.0.0.0"))
        assertFalse(Wake.matchesExpected("192.168.213.255","192.168.213.127"))
        assertTrue(Wake.matchesExpected("192.168.213.127","192.168.213.127"))
    }
    @Test fun legacyPairSurvivesUpgradeAndNewFieldsDoNotModifyCredentials(){
        val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        val legacy="pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray())
        val p=Pairing.parse(legacy);assertNull(p.wakeMac)
        val updated=p.withWake("02:12:34:56:78:9a","192.168.213.255")
        val restored=Pairing.parse(updated.invitation());assertEquals(updated.wakeMac,restored.wakeMac);assertEquals(updated.wakeBroadcast,restored.wakeBroadcast);assertEquals(p.origin,restored.origin);assertEquals(p.token,restored.token);assertEquals(p.pin,restored.pin);assertFalse(restored.wakeManual)
        val fresh=restored.withWake(null,null);assertNull(fresh.wakeMac);assertNull(fresh.wakeBroadcast)
        assertTrue(Pairing.parse(p.withWake("02:12:34:56:78:9a",null,true).invitation()).wakeManual)
    }
}
