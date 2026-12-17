#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial
"""Deterministically generate synthetic ZUGFeRD 2.x and XRechnung 3.0 sample files.

Outputs under ../samples/:
  1. valid-zugferd-invoice.pdf       - Clean hybrid PDF (XML IBAN matches visual PDF IBAN)
  2. fake-iban-tampered-zugferd.pdf  - Tampered hybrid PDF (XML IBAN differs from visual PDF IBAN)
  3. xrechnung-ubl.xml               - Valid XRechnung 3.0 UBL 2.1 Invoice XML

Uses only the Python standard library so anyone can regenerate identical byte-for-byte
samples with `python3 scripts/generate-samples.py`. All entities, addresses, VAT IDs,
and IBANs are 100% fictional test values.
"""

from __future__ import annotations

import zlib
from pathlib import Path

SAMPLES_DIR = Path(__file__).resolve().parent.parent / "samples"

VISIBLE_IBAN_SPACED = "DE89 3704 0044 0532 0130 00"
VISIBLE_IBAN_COMPACT = "DE89370400440532013000"
TAMPERED_IBAN_COMPACT = "DE44500105175407324931"
BIC = "COBADEFFXXX"

LINE_ITEMS = [
    ("1", 'Industrie-Drehmomentschlüssel Satz 1/2"', "4", "Stk", "C62", "620.00", "620,00 €", "19", "2480.00", "2.480,00 €"),
    ("2", "HM-Frässatz CNC 12-teilig", "3", "Stk", "C62", "415.00", "415,00 €", "19", "1245.00", "1.245,00 €"),
    ("3", "Kalibrierzertifikat DIN EN ISO 6789", "1", "Stk", "C62", "325.42", "325,42 €", "19", "325.42", "325,42 €"),
]


def build_cii_xml(iban_compact: str) -> bytes:
    """Build a valid EN 16931 ZUGFeRD 2.x / Factur-X CII XML payload."""
    lines_xml = []
    for pos, desc, qty, _unit_de, unit_code, unit_p, _unit_de_str, vat_pct, line_net, _net_de in LINE_ITEMS:
        escaped_desc = (
            desc.replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
            .replace('"', "&quot;")
        )
        lines_xml.append(
            f"""    <ram:IncludedSupplyChainTradeLineItem>
      <ram:AssociatedDocumentLineDocument>
        <ram:LineID>{pos}</ram:LineID>
      </ram:AssociatedDocumentLineDocument>
      <ram:SpecifiedTradeProduct>
        <ram:Name>{escaped_desc}</ram:Name>
      </ram:SpecifiedTradeProduct>
      <ram:SpecifiedLineTradeAgreement>
        <ram:NetPriceProductTradePrice>
          <ram:ChargeAmount>{unit_p}</ram:ChargeAmount>
        </ram:NetPriceProductTradePrice>
      </ram:SpecifiedLineTradeAgreement>
      <ram:SpecifiedLineTradeDelivery>
        <ram:BilledQuantity unitCode="{unit_code}">{qty}</ram:BilledQuantity>
      </ram:SpecifiedLineTradeDelivery>
      <ram:SpecifiedLineTradeSettlement>
        <ram:ApplicableTradeTax>
          <ram:TypeCode>VAT</ram:TypeCode>
          <ram:CategoryCode>S</ram:CategoryCode>
          <ram:RateApplicablePercent>{vat_pct}</ram:RateApplicablePercent>
        </ram:ApplicableTradeTax>
        <ram:SpecifiedTradeSettlementLineMonetarySummation>
          <ram:LineTotalAmount>{line_net}</ram:LineTotalAmount>
        </ram:SpecifiedTradeSettlementLineMonetarySummation>
      </ram:SpecifiedLineTradeSettlement>
    </ram:IncludedSupplyChainTradeLineItem>"""
        )

    joined_lines = "\n".join(lines_xml)
    xml = f"""<?xml version="1.0" encoding="UTF-8"?>
<rsm:CrossIndustryInvoice
  xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100"
  xmlns:ram="urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100"
  xmlns:qdt="urn:un:unece:uncefact:data:standard:QualifiedDataType:100"
  xmlns:udt="urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100">
  <rsm:ExchangedDocumentContext>
    <ram:GuidelineSpecifiedDocumentContextParameter>
      <ram:ID>urn:cen.eu:en16931:2017</ram:ID>
    </ram:GuidelineSpecifiedDocumentContextParameter>
  </rsm:ExchangedDocumentContext>
  <rsm:ExchangedDocument>
    <ram:ID>RE-2026-4812</ram:ID>
    <ram:TypeCode>380</ram:TypeCode>
    <ram:IssueDateTime>
      <udt:DateTimeString format="102">20261217</udt:DateTimeString>
    </ram:IssueDateTime>
  </rsm:ExchangedDocument>
  <rsm:SupplyChainTradeTransaction>
{joined_lines}
    <ram:ApplicableHeaderTradeAgreement>
      <ram:BuyerReference>EINKAUF-2026-4812</ram:BuyerReference>
      <ram:SellerTradeParty>
        <ram:Name>Mustermann Werkzeuge GmbH</ram:Name>
        <ram:PostalTradeAddress>
          <ram:PostcodeCode>40213</ram:PostcodeCode>
          <ram:LineOne>Musterstraße 12</ram:LineOne>
          <ram:CityName>Düsseldorf</ram:CityName>
          <ram:CountryID>DE</ram:CountryID>
        </ram:PostalTradeAddress>
        <ram:SpecifiedTaxRegistration>
          <ram:ID schemeID="VA">DE123456789</ram:ID>
        </ram:SpecifiedTaxRegistration>
      </ram:SellerTradeParty>
      <ram:BuyerTradeParty>
        <ram:Name>Beispielbau Nord GmbH</ram:Name>
        <ram:PostalTradeAddress>
          <ram:PostcodeCode>20457</ram:PostcodeCode>
          <ram:LineOne>Hafenstraße 44</ram:LineOne>
          <ram:CityName>Hamburg</ram:CityName>
          <ram:CountryID>DE</ram:CountryID>
        </ram:PostalTradeAddress>
      </ram:BuyerTradeParty>
    </ram:ApplicableHeaderTradeAgreement>
    <ram:ApplicableHeaderTradeDelivery>
      <ram:ActualDeliverySupplyChainEvent>
        <ram:OccurrenceDateTime>
          <udt:DateTimeString format="102">20261217</udt:DateTimeString>
        </ram:OccurrenceDateTime>
      </ram:ActualDeliverySupplyChainEvent>
    </ram:ApplicableHeaderTradeDelivery>
    <ram:ApplicableHeaderTradeSettlement>
      <ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>
      <ram:SpecifiedTradeSettlementPaymentMeans>
        <ram:TypeCode>58</ram:TypeCode>
        <ram:PayeePartyCreditorFinancialAccount>
          <ram:IBANID>{iban_compact}</ram:IBANID>
        </ram:PayeePartyCreditorFinancialAccount>
        <ram:PayeeSpecifiedCreditorFinancialInstitution>
          <ram:BICID>{BIC}</ram:BICID>
        </ram:PayeeSpecifiedCreditorFinancialInstitution>
      </ram:SpecifiedTradeSettlementPaymentMeans>
      <ram:ApplicableTradeTax>
        <ram:CalculatedAmount>769.58</ram:CalculatedAmount>
        <ram:TypeCode>VAT</ram:TypeCode>
        <ram:BasisAmount>4050.42</ram:BasisAmount>
        <ram:CategoryCode>S</ram:CategoryCode>
        <ram:RateApplicablePercent>19</ram:RateApplicablePercent>
      </ram:ApplicableTradeTax>
      <ram:BillingSpecifiedPeriod>
        <ram:StartDateTime>
          <udt:DateTimeString format="102">20261201</udt:DateTimeString>
        </ram:StartDateTime>
        <ram:EndDateTime>
          <udt:DateTimeString format="102">20261217</udt:DateTimeString>
        </ram:EndDateTime>
      </ram:BillingSpecifiedPeriod>
      <ram:SpecifiedTradePaymentTerms>
        <ram:Description>Zahlbar innerhalb von 14 Tagen ohne Abzug.</ram:Description>
        <ram:DueDateDateTime>
          <udt:DateTimeString format="102">20261231</udt:DateTimeString>
        </ram:DueDateDateTime>
      </ram:SpecifiedTradePaymentTerms>
      <ram:SpecifiedTradeSettlementHeaderMonetarySummation>
        <ram:LineTotalAmount>4050.42</ram:LineTotalAmount>
        <ram:TaxBasisTotalAmount>4050.42</ram:TaxBasisTotalAmount>
        <ram:TaxTotalAmount currencyID="EUR">769.58</ram:TaxTotalAmount>
        <ram:GrandTotalAmount>4820.00</ram:GrandTotalAmount>
        <ram:DuePayableAmount>4820.00</ram:DuePayableAmount>
      </ram:SpecifiedTradeSettlementHeaderMonetarySummation>
    </ram:ApplicableHeaderTradeSettlement>
  </rsm:SupplyChainTradeTransaction>
</rsm:CrossIndustryInvoice>
"""
    return xml.encode("utf-8")


def build_xrechnung_ubl_xml() -> bytes:
    """Build a valid XRechnung 3.0 UBL 2.1 Invoice XML payload."""
    lines_xml = []
    for pos, desc, qty, _unit_de, unit_code, unit_p, _unit_de_str, vat_pct, line_net, _net_de in LINE_ITEMS:
        escaped_desc = (
            desc.replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
            .replace('"', "&quot;")
        )
        lines_xml.append(
            f"""  <cac:InvoiceLine>
    <cbc:ID>{pos}</cbc:ID>
    <cbc:InvoicedQuantity unitCode="{unit_code}">{qty}</cbc:InvoicedQuantity>
    <cbc:LineExtensionAmount currencyID="EUR">{line_net}</cbc:LineExtensionAmount>
    <cac:Item>
      <cbc:Name>{escaped_desc}</cbc:Name>
      <cac:ClassifiedTaxCategory>
        <cbc:ID>S</cbc:ID>
        <cbc:Percent>{vat_pct}</cbc:Percent>
        <cac:TaxScheme>
          <cbc:ID>VAT</cbc:ID>
        </cac:TaxScheme>
      </cac:ClassifiedTaxCategory>
    </cac:Item>
    <cac:Price>
      <cbc:PriceAmount currencyID="EUR">{unit_p}</cbc:PriceAmount>
    </cac:Price>
  </cac:InvoiceLine>"""
        )

    joined_lines = "\n".join(lines_xml)
    xml = f"""<?xml version="1.0" encoding="UTF-8"?>
<ubl:Invoice
  xmlns:ubl="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2"
  xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2"
  xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>
  <cbc:ID>RE-2026-4812</cbc:ID>
  <cbc:IssueDate>2026-12-17</cbc:IssueDate>
  <cbc:DueDate>2026-12-31</cbc:DueDate>
  <cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cbc:BuyerReference>04011000-12345-67</cbc:BuyerReference>
  <cac:InvoicePeriod>
    <cbc:StartDate>2026-12-01</cbc:StartDate>
    <cbc:EndDate>2026-12-17</cbc:EndDate>
  </cac:InvoicePeriod>
  <cac:AccountingSupplierParty>
    <cac:Party>
      <cac:PostalAddress>
        <cbc:StreetName>Musterstraße 12</cbc:StreetName>
        <cbc:CityName>Düsseldorf</cbc:CityName>
        <cbc:PostalZone>40213</cbc:PostalZone>
        <cac:Country>
          <cbc:IdentificationCode>DE</cbc:IdentificationCode>
        </cac:Country>
      </cac:PostalAddress>
      <cac:PartyTaxScheme>
        <cbc:CompanyID>DE123456789</cbc:CompanyID>
        <cac:TaxScheme>
          <cbc:ID>VAT</cbc:ID>
        </cac:TaxScheme>
      </cac:PartyTaxScheme>
      <cac:PartyLegalEntity>
        <cbc:RegistrationName>Mustermann Werkzeuge GmbH</cbc:RegistrationName>
      </cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty>
    <cac:Party>
      <cac:PostalAddress>
        <cbc:StreetName>Hafenstraße 44</cbc:StreetName>
        <cbc:CityName>Hamburg</cbc:CityName>
        <cbc:PostalZone>20457</cbc:PostalZone>
        <cac:Country>
          <cbc:IdentificationCode>DE</cbc:IdentificationCode>
        </cac:Country>
      </cac:PostalAddress>
      <cac:PartyLegalEntity>
        <cbc:RegistrationName>Beispielbau Nord GmbH</cbc:RegistrationName>
      </cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingCustomerParty>
  <cac:PaymentMeans>
    <cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>
    <cac:PayeeFinancialAccount>
      <cbc:ID>{VISIBLE_IBAN_COMPACT}</cbc:ID>
      <cac:FinancialInstitutionBranch>
        <cbc:ID>{BIC}</cbc:ID>
      </cac:FinancialInstitutionBranch>
    </cac:PayeeFinancialAccount>
  </cac:PaymentMeans>
  <cac:PaymentTerms>
    <cbc:Note>Zahlbar innerhalb von 14 Tagen ohne Abzug.</cbc:Note>
  </cac:PaymentTerms>
  <cac:TaxTotal>
    <cbc:TaxAmount currencyID="EUR">769.58</cbc:TaxAmount>
    <cac:TaxSubtotal>
      <cbc:TaxableAmount currencyID="EUR">4050.42</cbc:TaxableAmount>
      <cbc:TaxAmount currencyID="EUR">769.58</cbc:TaxAmount>
      <cac:TaxCategory>
        <cbc:ID>S</cbc:ID>
        <cbc:Percent>19</cbc:Percent>
        <cac:TaxScheme>
          <cbc:ID>VAT</cbc:ID>
        </cac:TaxScheme>
      </cac:TaxCategory>
    </cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:LegalMonetaryTotal>
    <cbc:LineExtensionAmount currencyID="EUR">4050.42</cbc:LineExtensionAmount>
    <cbc:TaxExclusiveAmount currencyID="EUR">4050.42</cbc:TaxExclusiveAmount>
    <cbc:TaxInclusiveAmount currencyID="EUR">4820.00</cbc:TaxInclusiveAmount>
    <cbc:PayableAmount currencyID="EUR">4820.00</cbc:PayableAmount>
  </cac:LegalMonetaryTotal>
{joined_lines}
</ubl:Invoice>
"""
    return xml.encode("utf-8")


def encode_winansi_literal(text: str) -> str:
    """Encode a Unicode string as a PDF literal string using WinAnsiEncoding octal escapes."""
    raw = text.encode("cp1252")
    parts: list[str] = []
    for b in raw:
        if b in (ord("\\"), ord("("), ord(")")):
            parts.append("\\" + chr(b))
        elif 32 <= b <= 126:
            parts.append(chr(b))
        else:
            parts.append(f"\\{b:03o}")
    return "(" + "".join(parts) + ")"


# Standard Adobe AFM glyph widths (per 1000 em) for Helvetica and Helvetica-Bold.
_HELVETICA_W: dict[str, int] = {
    " ": 278, "!": 278, '"': 355, "%": 889, "&": 667, "'": 191, "(": 333, ")": 333,
    "+": 584, ",": 278, "-": 333, ".": 278, "/": 278, ":": 278, ";": 278,
    "0": 556, "1": 556, "2": 556, "3": 556, "4": 556, "5": 556, "6": 556, "7": 556, "8": 556, "9": 556,
    "A": 667, "B": 667, "C": 722, "D": 722, "E": 667, "F": 611, "G": 778, "H": 722, "I": 278, "J": 500,
    "K": 667, "L": 556, "M": 833, "N": 722, "O": 778, "P": 667, "Q": 778, "R": 722, "S": 667, "T": 611,
    "U": 722, "V": 667, "W": 944, "X": 667, "Y": 667, "Z": 611,
    "a": 556, "b": 556, "c": 500, "d": 556, "e": 556, "f": 278, "g": 556, "h": 556, "i": 222, "j": 222,
    "k": 500, "l": 222, "m": 833, "n": 556, "o": 556, "p": 556, "q": 556, "r": 333, "s": 500, "t": 278,
    "u": 556, "v": 500, "w": 722, "x": 500, "y": 500, "z": 500,
    "€": 556, "ä": 556, "ö": 556, "ü": 556, "Ä": 667, "Ö": 778, "Ü": 722, "ß": 611, "·": 278,
}

_HELVETICA_BOLD_W: dict[str, int] = {
    " ": 278, "!": 333, '"': 474, "%": 889, "&": 722, "'": 238, "(": 333, ")": 333,
    "+": 584, ",": 278, "-": 333, ".": 278, "/": 278, ":": 333, ";": 333,
    "0": 556, "1": 556, "2": 556, "3": 556, "4": 556, "5": 556, "6": 556, "7": 556, "8": 556, "9": 556,
    "A": 722, "B": 722, "C": 722, "D": 722, "E": 667, "F": 611, "G": 778, "H": 722, "I": 278, "J": 556,
    "K": 722, "L": 611, "M": 833, "N": 722, "O": 778, "P": 667, "Q": 778, "R": 722, "S": 667, "T": 611,
    "U": 722, "V": 667, "W": 944, "X": 667, "Y": 667, "Z": 611,
    "a": 556, "b": 611, "c": 556, "d": 611, "e": 556, "f": 333, "g": 611, "h": 611, "i": 278, "j": 278,
    "k": 556, "l": 278, "m": 889, "n": 611, "o": 611, "p": 611, "q": 611, "r": 389, "s": 556, "t": 333,
    "u": 611, "v": 556, "w": 778, "x": 556, "y": 556, "z": 500,
    "€": 556, "ä": 556, "ö": 611, "ü": 611, "Ä": 722, "Ö": 778, "Ü": 722, "ß": 611, "·": 278,
}


def estimate_helvetica_width(text: str, font_size: float, bold: bool = False) -> float:
    """Compute exact Helvetica / Helvetica-Bold string width in points from AFM metrics."""
    table = _HELVETICA_BOLD_W if bold else _HELVETICA_W
    total_units = sum(table.get(ch, 556) for ch in text)
    return (total_units / 1000.0) * font_size


def build_invoice_content_stream() -> bytes:
    """Render a crisp, clean A4 German business invoice using standard Type1 Helvetica fonts."""
    ops: list[str] = []

    def fill_rect(x: float, y: float, w: float, h: float, r: float, g: float, b: float) -> None:
        ops.append(f"q {r:.3f} {g:.3f} {b:.3f} rg {x:.2f} {y:.2f} {w:.2f} {h:.2f} re f Q")

    def stroke_rect(
        x: float, y: float, w: float, h: float, r: float, g: float, b: float, lw: float = 0.75
    ) -> None:
        ops.append(
            f"q {lw:.2f} w {r:.3f} {g:.3f} {b:.3f} RG {x:.2f} {y:.2f} {w:.2f} {h:.2f} re S Q"
        )

    def hline(x1: float, x2: float, y: float, r: float, g: float, b: float, lw: float = 0.6) -> None:
        ops.append(f"q {lw:.2f} w {r:.3f} {g:.3f} {b:.3f} RG {x1:.2f} {y:.2f} m {x2:.2f} {y:.2f} l S Q")

    def draw_text(
        text: str,
        x: float,
        y: float,
        font: str = "F1",
        size: float = 10.0,
        rgb: tuple[float, float, float] = (0.09, 0.12, 0.17),
    ) -> None:
        lit = encode_winansi_literal(text)
        ops.append(
            f"BT /{font} {size:.1f} Tf {rgb[0]:.3f} {rgb[1]:.3f} {rgb[2]:.3f} rg "
            f"1 0 0 1 {x:.2f} {y:.2f} Tm {lit} Tj ET"
        )

    def draw_text_right(
        text: str,
        right_x: float,
        y: float,
        font: str = "F1",
        size: float = 10.0,
        rgb: tuple[float, float, float] = (0.09, 0.12, 0.17),
    ) -> None:
        w = estimate_helvetica_width(text, size, bold=(font == "F2"))
        draw_text(text, right_x - w, y, font=font, size=size, rgb=rgb)

    # Top accent banner
    fill_rect(0, 824, 595, 18, 0.06, 0.09, 0.16)

    # Vendor header (left)
    draw_text("Mustermann Werkzeuge GmbH", 48, 782, font="F2", size=17.0, rgb=(0.06, 0.09, 0.16))
    draw_text(
        "Musterstraße 12 · 40213 Düsseldorf · Deutschland",
        48,
        765,
        font="F1",
        size=9.0,
        rgb=(0.35, 0.40, 0.48),
    )
    draw_text(
        "USt-IdNr.: DE123456789 · Amtsgericht Düsseldorf HRB 99999 (fiktiv)",
        48,
        752,
        font="F1",
        size=8.5,
        rgb=(0.45, 0.50, 0.57),
    )

    # Document title (right)
    draw_text_right("RECHNUNG", 547, 782, font="F2", size=20.0, rgb=(0.06, 0.09, 0.16))
    draw_text_right("ZUGFeRD 2.x / EN 16931", 547, 765, font="F1", size=8.5, rgb=(0.35, 0.40, 0.48))

    hline(48, 547, 738, 0.84, 0.87, 0.91, 0.8)

    # Sender window line + Recipient address (left)
    draw_text(
        "Mustermann Werkzeuge GmbH · Musterstraße 12 · 40213 Düsseldorf",
        48,
        712,
        font="F1",
        size=7.5,
        rgb=(0.45, 0.50, 0.57),
    )
    draw_text("Beispielbau Nord GmbH", 48, 694, font="F2", size=11.0, rgb=(0.06, 0.09, 0.16))
    draw_text("Hafenstraße 44", 48, 679, font="F1", size=10.0)
    draw_text("20457 Hamburg", 48, 665, font="F1", size=10.0)
    draw_text("Deutschland", 48, 651, font="F1", size=10.0)

    # Invoice metadata box (right)
    fill_rect(342, 636, 205, 86, 0.965, 0.973, 0.984)
    stroke_rect(342, 636, 205, 86, 0.84, 0.87, 0.91, 0.6)
    meta_rows = [
        ("Rechnungsnummer:", "RE-2026-4812", True),
        ("Rechnungsdatum:", "17.12.2026", False),
        ("Leistungszeitraum:", "01.12. - 17.12.2026", False),
        ("Fällig bis:", "31.12.2026", False),
        ("Referenz:", "EINKAUF-2026-4812", False),
    ]
    my = 706.0
    for label, val, is_bold in meta_rows:
        draw_text(label, 352, my, font="F1", size=8.5, rgb=(0.35, 0.40, 0.48))
        draw_text_right(val, 537, my, font="F2" if is_bold else "F1", size=8.5, rgb=(0.06, 0.09, 0.16))
        my -= 15.0

    # Intro line
    draw_text(
        "Sehr geehrte Damen und Herren, wir erlauben uns, folgende Lieferungen und Leistungen zu berechnen:",
        48,
        604,
        font="F1",
        size=9.5,
        rgb=(0.20, 0.25, 0.33),
    )

    # Line items table header
    fill_rect(48, 566, 499, 22, 0.06, 0.09, 0.16)
    white = (1.0, 1.0, 1.0)
    draw_text("Pos.", 56, 573, font="F2", size=8.5, rgb=white)
    draw_text("Beschreibung", 90, 573, font="F2", size=8.5, rgb=white)
    draw_text_right("Menge", 352, 573, font="F2", size=8.5, rgb=white)
    draw_text_right("Einzelpreis", 424, 573, font="F2", size=8.5, rgb=white)
    draw_text_right("USt", 464, 573, font="F2", size=8.5, rgb=white)
    draw_text_right("Nettobetrag", 539, 573, font="F2", size=8.5, rgb=white)

    # Line item rows
    row_y = 546.0
    for idx, (pos, desc, qty, unit_de, _uc, _up, unit_de_str, vat_pct, _ln, net_de) in enumerate(LINE_ITEMS):
        if idx % 2 == 1:
            fill_rect(48, row_y - 8, 499, 24, 0.973, 0.980, 0.988)
        draw_text(pos, 56, row_y, font="F1", size=9.5)
        draw_text(desc, 90, row_y, font="F1", size=9.5)
        draw_text_right(f"{qty} {unit_de}", 352, row_y, font="F1", size=9.5)
        draw_text_right(unit_de_str, 424, row_y, font="F1", size=9.5)
        draw_text_right(f"{vat_pct} %", 464, row_y, font="F1", size=9.5)
        draw_text_right(net_de, 539, row_y, font="F2", size=9.5)
        hline(48, 547, row_y - 8, 0.88, 0.90, 0.93, 0.5)
        row_y -= 26.0

    # Totals summary block (right)
    tot_y = 446.0
    draw_text("Nettobetrag (19 % USt)", 320, tot_y, font="F1", size=9.5, rgb=(0.25, 0.30, 0.38))
    draw_text_right("4.050,42 €", 539, tot_y, font="F1", size=9.5)
    hline(320, 547, tot_y - 7, 0.88, 0.90, 0.93, 0.5)

    draw_text("Umsatzsteuer (19 %)", 320, tot_y - 22, font="F1", size=9.5, rgb=(0.25, 0.30, 0.38))
    draw_text_right("769,58 €", 539, tot_y - 22, font="F1", size=9.5)

    fill_rect(316, tot_y - 58, 231, 26, 0.937, 0.957, 0.984)
    stroke_rect(316, tot_y - 58, 231, 26, 0.06, 0.09, 0.16, 0.8)
    draw_text("Rechnungsbetrag (Brutto)", 324, tot_y - 49, font="F2", size=10.5, rgb=(0.06, 0.09, 0.16))
    draw_text_right("4.820,00 €", 539, tot_y - 49, font="F2", size=11.0, rgb=(0.06, 0.09, 0.16))

    # Payment & Bank details box
    fill_rect(48, 264, 499, 96, 0.973, 0.980, 0.988)
    stroke_rect(48, 264, 499, 96, 0.80, 0.84, 0.89, 0.7)
    draw_text("Zahlungsinformationen", 62, 342, font="F2", size=10.0, rgb=(0.06, 0.09, 0.16))
    draw_text(
        "Bitte überweisen Sie den Rechnungsbetrag von 4.820,00 € bis zum 31.12.2026 unter Angabe",
        62,
        324,
        font="F1",
        size=9.0,
        rgb=(0.25, 0.30, 0.38),
    )
    draw_text(
        "der Rechnungsnummer RE-2026-4812 ohne Abzug auf das unten angegebene Konto.",
        62,
        311,
        font="F1",
        size=9.0,
        rgb=(0.25, 0.30, 0.38),
    )
    draw_text("Kontoinhaber: Mustermann Werkzeuge GmbH", 62, 291, font="F1", size=9.0)
    draw_text(
        f"IBAN: {VISIBLE_IBAN_SPACED}   BIC: {BIC}",
        62,
        275,
        font="F2",
        size=10.0,
        rgb=(0.06, 0.09, 0.16),
    )

    # Closing note
    draw_text(
        "Vielen Dank für Ihren Auftrag und das entgegengebrachte Vertrauen.",
        48,
        232,
        font="F1",
        size=9.5,
        rgb=(0.25, 0.30, 0.38),
    )

    # Footer
    hline(48, 547, 86, 0.84, 0.87, 0.91, 0.6)
    draw_text(
        "Mustermann Werkzeuge GmbH · Musterstraße 12 · 40213 Düsseldorf · USt-IdNr.: DE123456789",
        48,
        70,
        font="F1",
        size=7.5,
        rgb=(0.45, 0.50, 0.57),
    )
    draw_text(
        f"Bankverbindung: Musterbank Düsseldorf · IBAN {VISIBLE_IBAN_SPACED} · BIC {BIC}",
        48,
        58,
        font="F1",
        size=7.5,
        rgb=(0.45, 0.50, 0.57),
    )
    draw_text(
        "100 % fiktive Testrechnung (synthetische Test-IBANs, Mod-97 gültig) · klaracase-erechnung",
        48,
        46,
        font="F1",
        size=7.5,
        rgb=(0.55, 0.60, 0.67),
    )

    return ("\n".join(ops) + "\n").encode("ascii")


def build_hybrid_pdf(content_stream: bytes, xml_bytes: bytes, title: str) -> bytes:
    """Assemble a clean PDF 1.7 document with embedded factur-x.xml (/Names + /AF)."""
    compressed_content = zlib.compress(content_stream, level=9)
    compressed_xml = zlib.compress(xml_bytes, level=9)

    objs: list[bytes] = []

    # 1: Catalog
    objs.append(
        b"<< /Type /Catalog /Pages 2 0 R /Lang (de-DE) "
        b"/Names << /EmbeddedFiles << /Names [(factur-x.xml) 7 0 R] >> >> "
        b"/AF [7 0 R] >>"
    )
    # 2: Pages
    objs.append(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    # 3: Page
    objs.append(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        b"/Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> "
        b"/Contents 6 0 R >>"
    )
    # 4: Font F1 (Helvetica)
    objs.append(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
    )
    # 5: Font F2 (Helvetica-Bold)
    objs.append(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
    )
    # 6: Page Content Stream
    objs.append(
        f"<< /Filter /FlateDecode /Length {len(compressed_content)} >>\nstream\n".encode("ascii")
        + compressed_content
        + b"\nendstream"
    )
    # 7: Filespec for factur-x.xml
    objs.append(
        b"<< /Type /Filespec /F (factur-x.xml) /UF (factur-x.xml) "
        b"/Desc (Factur-X / ZUGFeRD 2.x EN 16931 Invoice XML) "
        b"/AFRelationship /Alternative "
        b"/EF << /F 8 0 R /UF 8 0 R >> >>"
    )
    # 8: EmbeddedFile stream
    objs.append(
        (
            f"<< /Type /EmbeddedFile /Subtype /text#2Fxml /Filter /FlateDecode "
            f"/Params << /Size {len(xml_bytes)} /ModDate (D:20261217120000+01'00') >> "
            f"/Length {len(compressed_xml)} >>\nstream\n"
        ).encode("ascii")
        + compressed_xml
        + b"\nendstream"
    )
    # 9: Info dict
    title_lit = encode_winansi_literal(title).encode("ascii")
    objs.append(
        b"<< /Title "
        + title_lit
        + b" /Author (Mustermann Werkzeuge GmbH) "
        + b"/Creator (klaracase-erechnung sample generator) "
        + b"/Producer (klaracase-erechnung) "
        + b"/CreationDate (D:20261217120000+01'00') >>"
    )

    buf = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets: list[int] = []
    for idx, obj in enumerate(objs, start=1):
        offsets.append(len(buf))
        buf.extend(f"{idx} 0 obj\n".encode("ascii"))
        buf.extend(obj)
        buf.extend(b"\nendobj\n")

    xref_pos = len(buf)
    buf.extend(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode("ascii"))
    for off in offsets:
        buf.extend(f"{off:010d} 00000 n \n".encode("ascii"))

    buf.extend(
        (
            f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R /Info 9 0 R >>\n"
            f"startxref\n{xref_pos}\n%%EOF\n"
        ).encode("ascii")
    )
    return bytes(buf)


def main() -> None:
    SAMPLES_DIR.mkdir(parents=True, exist_ok=True)
    content_stream = build_invoice_content_stream()

    valid_xml = build_cii_xml(VISIBLE_IBAN_COMPACT)
    valid_pdf = build_hybrid_pdf(
        content_stream,
        valid_xml,
        "Rechnung RE-2026-4812 - Mustermann Werkzeuge GmbH (ZUGFeRD Valid)",
    )
    (SAMPLES_DIR / "valid-zugferd-invoice.pdf").write_bytes(valid_pdf)

    tampered_xml = build_cii_xml(TAMPERED_IBAN_COMPACT)
    tampered_pdf = build_hybrid_pdf(
        content_stream,
        tampered_xml,
        "Rechnung RE-2026-4812 - Mustermann Werkzeuge GmbH (ZUGFeRD IBAN Tampered Demo)",
    )
    (SAMPLES_DIR / "fake-iban-tampered-zugferd.pdf").write_bytes(tampered_pdf)

    ubl_xml = build_xrechnung_ubl_xml()
    (SAMPLES_DIR / "xrechnung-ubl.xml").write_bytes(ubl_xml)

    print("Generated synthetic samples:")
    for name in (
        "valid-zugferd-invoice.pdf",
        "fake-iban-tampered-zugferd.pdf",
        "xrechnung-ubl.xml",
    ):
        p = SAMPLES_DIR / name
        print(f"  {p.name}: {p.stat().st_size} bytes")


if __name__ == "__main__":
    main()
