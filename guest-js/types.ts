export type ScaleOption = 'noscale' | 'shrink' | 'fit' | 'stretch'
export type MethodOption = 'duplex' | 'duplexshort' | 'duplexlong' | 'simplex'
export type PaperOption = 'A2' | 'A3' | 'A4' | 'A5' | 'A6' | 'letter' | 'legal' | 'tabloid' | 'statement' | 'auto'
export type OrientationOption = 'portrait' | 'landscape'
export type ColorType = 'color' | 'monochrome'
export type QualityOption = 'draft' | 'normal' | 'high'
export type PagesPerSheet = 1 | 2 | 4 | 6 | 9 | 16

/** Paper size in millimeters, as the paper is fed. */
export interface PaperSize {
  width: number
  height: number
}

/** Distance in millimeters. Negative values move left and up. */
export interface PrintOffset {
  x?: number
  y?: number
}

export interface Printer {
  id: string
  name: string
  driver_name?: string | null
  job_count?: number | null
  print_processor?: string | null
  port_name?: string | null
  share_name?: string | null
  computer_name?: string | null
  printer_status?: number | null
  shared: boolean
  printer_type?: number | null
  /** Compatibility alias for the Tauri v1 API. */
  type?: number | null
  priority?: number | null
  is_default: boolean
}

export interface PrinterCapabilities {
  printer_name: string
  color?: boolean | null
  collate?: boolean | null
  duplexing_mode?: string | null
  paper_size?: string | null
  supports_color?: boolean | null
  supports_duplex?: boolean | null
  /** The lists are `null` where the platform cannot provide them. */
  supported_papers?: PrinterPaper[] | null
  supported_trays?: PrinterChoice[] | null
  supported_media_types?: PrinterChoice[] | null
}

/** Pass `name` as `print_setting.paper`. Sizes are in millimeters. */
export interface PrinterPaper extends PaperSize {
  name: string
}

/** Pass `name` as `print_setting.tray` or `print_setting.media_type`. */
export interface PrinterChoice {
  name: string
  label?: string | null
}

export interface RangeOptions {
  from: number
  to: number
}

export interface PrintSettings {
  /**
   * Standard size, custom size in millimeters, or a name from
   * `PrinterCapabilities.supported_papers`. Defaults to `A4`; use `auto` for
   * the paper configured in the printer, which is what receipts usually need.
   */
  paper?: PaperOption | PaperSize | (string & {})
  /** Kind of paper, by a name from `PrinterCapabilities.supported_media_types`. */
  media_type?: string
  method?: MethodOption
  /** A number is a percentage of the original size. */
  scale?: ScaleOption | number
  color_type?: ColorType
  orientation?: OrientationOption
  repeat?: number
  range?: RangeOptions | string
  page_subset?: 'odd' | 'even'
  collate?: boolean
  /** Number, or a name from `PrinterCapabilities.supported_trays`. */
  tray?: number | string
  center?: boolean
  quality?: QualityOption
  /** Prints several pages on each side. Pages are shrunk to fit. */
  pages_per_sheet?: PagesPerSheet
  /** Prints the last page first. */
  reverse?: boolean
  /** Turns pages whose orientation differs from the paper. Defaults to `true`. */
  auto_rotate?: boolean
  /** Moves the content, for example to align it with pre-cut labels. */
  offset?: PrintOffset
  /** Name shown in the print queue. Defaults to the file name. */
  job_name?: string
}

export interface SizeOptions {
  height: number
  width: number
}

export interface PrinterTarget {
  id?: string
  name?: string
}

export interface PrintOptions extends PrinterTarget {
  preview?: boolean
  page_size?: SizeOptions
  print_setting?: PrintSettings
  remove_temp?: boolean
}

export type BinaryData = Uint8Array | ArrayBuffer

export interface PrintFileOptions extends PrinterTarget {
  path?: string
  file?: BinaryData
  print_setting?: PrintSettings
  remove_temp?: boolean
}

export type PrintType = 'text' | 'barCode' | 'qrCode' | 'image' | 'table'
export type PrintPosition = 'left' | 'center' | 'right'
export type PrintStyle = Partial<CSSStyleDeclaration>

export interface PrintTableField {
  type: 'text' | 'image'
  value?: string
  path?: string
  style?: PrintStyle
  width?: string
  height?: string
}

export interface PrintData {
  type: PrintType
  value?: string
  style?: PrintStyle
  width?: number
  height?: number
  fontsize?: number
  displayValue?: boolean
  position?: PrintPosition
  path?: string
  url?: string
  tableHeader?: Array<PrintTableField | string>
  tableBody?: Array<Array<PrintTableField | string>>
  tableFooter?: Array<PrintTableField | string>
  tableHeaderStyle?: PrintStyle
  tableBodyStyle?: PrintStyle
  tableFooterStyle?: PrintStyle
}

export interface JobStatus {
  code: number
  name: string
  description: string
}

export interface PrintJob {
  id: string
  job_id: number
  document_name?: string | null
  total_pages?: number | null
  position?: number | null
  size?: number | null
  username?: string | null
  pages_printed?: number | null
  job_time?: number | null
  computer_name?: string | null
  data_type?: string | null
  printer_name: string
  priority?: number | null
  submitted_time?: string | null
  job_status: JobStatus
}

export interface PrintResult {
  success: boolean
  message: string
}
